//! Ленивый доступ к узлам: дети контейнера, значения, путь до смещения.

use crate::index::{is_ws, skip_string, CKind, Index};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
    Invalid,
    // XML
    Element,
    Attribute,
    Text,
    Comment,
    CData,
    Pi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    pub fn len(&self) -> u64 {
        self.end - self.start
    }
}

#[derive(Clone, Debug)]
pub struct Child {
    pub index: u64,
    /// Ключ в кавычках (для детей объекта).
    pub key: Option<Span>,
    pub value: Span,
    pub kind: ValueKind,
}

#[derive(Clone, Copy, Debug)]
pub struct ContainerInfo {
    pub start: u64,
    pub end: u64,
    pub kind: CKind,
    pub child_count: u64,
    pub truncated: bool,
}

/// Где именно оказалось смещение.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitPlace {
    Key,
    Value,
    /// Скобки, запятые, пробелы.
    Structural,
}

#[derive(Clone, Debug)]
pub struct Location {
    /// Путь от корня документа. Первый шаг — значение верхнего уровня.
    pub path: Vec<Child>,
    pub place: HitPlace,
}

pub fn kind_of(b: u8) -> ValueKind {
    match b {
        b'{' => ValueKind::Object,
        b'[' => ValueKind::Array,
        b'"' => ValueKind::String,
        b't' | b'f' => ValueKind::Bool,
        b'n' => ValueKind::Null,
        b'-' | b'0'..=b'9' => ValueKind::Number,
        _ => ValueKind::Invalid,
    }
}

#[derive(Clone, Copy)]
pub struct View<'a> {
    pub data: &'a [u8],
    pub idx: &'a Index,
}

impl<'a> View<'a> {
    fn limit(&self) -> usize {
        self.idx.limit as usize
    }

    pub fn root(&self) -> ContainerInfo {
        let r = &self.idx.root;
        ContainerInfo { start: r.start, end: r.end, kind: r.kind, child_count: r.child_count, truncated: r.truncated }
    }

    /// Конец значения, начинающегося в `pos`.
    pub fn skip_value(&self, pos: u64) -> u64 {
        if self.idx.xml {
            return crate::xml::skip_element(self, pos as usize) as u64;
        }
        let lim = self.limit();
        let d = self.data;
        let p = pos as usize;
        if p >= lim {
            return lim as u64;
        }
        match d[p] {
            b'{' | b'[' => {
                if let Some(c) = self.idx.big_at(pos) {
                    return c.end.min(lim as u64);
                }
                let mut depth = 0u32;
                let mut j = p;
                while j < lim {
                    match d[j] {
                        b'"' => match skip_string(&d[..lim], j) {
                            Some(e) => {
                                j = e;
                                continue;
                            }
                            None => return lim as u64,
                        },
                        b'{' | b'[' => depth += 1,
                        b'}' | b']' => {
                            depth -= 1;
                            if depth == 0 {
                                return j as u64 + 1;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                lim as u64
            }
            b'"' => skip_string(&d[..lim], p).unwrap_or(lim) as u64,
            _ => {
                let mut j = p;
                while j < lim && !is_ws(d[j]) && !matches!(d[j], b',' | b'}' | b']' | b':') {
                    j += 1;
                }
                if j == p {
                    j += 1;
                }
                j as u64
            }
        }
    }

    /// Информация о контейнере, который начинается в `pos` (там должна быть '{' или '[').
    pub fn container(&self, pos: u64) -> ContainerInfo {
        if self.idx.xml {
            return crate::xml::container(self, pos);
        }
        if let Some(c) = self.idx.big_at(pos) {
            return ContainerInfo { start: c.start, end: c.end, kind: c.kind, child_count: c.child_count, truncated: c.truncated };
        }
        let kind = if self.data.get(pos as usize) == Some(&b'{') { CKind::Object } else { CKind::Array };
        let end = self.skip_value(pos);
        let truncated = end >= self.idx.limit && self.data.get(end as usize - 1).map_or(true, |b| !matches!(b, b'}' | b']'));
        let mut info = ContainerInfo { start: pos, end, kind, child_count: 0, truncated };
        info.child_count = self.iter_from(&info, pos + 1, 0).count() as u64;
        info
    }

    fn iter_from(&self, c: &ContainerInfo, pos: u64, idx: u64) -> ChildIter<'a> {
        let end = if c.kind == CKind::Document { self.idx.limit } else { c.end.min(self.idx.limit) };
        ChildIter { v: *self, kind: c.kind, pos: pos as usize, end: end as usize, idx, done: false }
    }

    /// Точка старта для поиска ребёнка с номером `from`.
    fn start_for_index(&self, c: &ContainerInfo, from: u64) -> (u64, u64) {
        let big = if c.kind == CKind::Document { Some(&self.idx.root) } else { self.idx.big_at(c.start) };
        let first = if c.kind == CKind::Document { c.start } else { c.start + 1 };
        if let Some(b) = big {
            let cps = self.idx.cps(b);
            let k = cps.partition_point(|cp| cp.index <= from);
            if k > 0 {
                return (cps[k - 1].offset, cps[k - 1].index);
            }
        }
        (first, 0)
    }

    fn start_for_offset(&self, c: &ContainerInfo, off: u64) -> (u64, u64) {
        let big = if c.kind == CKind::Document { Some(&self.idx.root) } else { self.idx.big_at(c.start) };
        let first = if c.kind == CKind::Document { c.start } else { c.start + 1 };
        if let Some(b) = big {
            let cps = self.idx.cps(b);
            let k = cps.partition_point(|cp| cp.offset <= off);
            if k > 0 {
                return (cps[k - 1].offset, cps[k - 1].index);
            }
        }
        (first, 0)
    }

    /// Дети с номерами [from, from+max).
    pub fn children(&self, c: &ContainerInfo, from: u64, max: usize) -> Vec<Child> {
        if self.idx.xml {
            return crate::xml::children(self, c, from, max);
        }
        let (pos, idx) = self.start_for_index(c, from);
        self.iter_from(c, pos, idx).skip_while(|ch| ch.index < from).take(max).collect()
    }

    /// Путь до узла, содержащего смещение `off`.
    pub fn locate(&self, off: u64) -> Location {
        if self.idx.xml {
            return crate::xml::locate(self, off);
        }
        let mut path = Vec::new();
        let mut cur = self.root();
        loop {
            let (pos, idx) = self.start_for_offset(&cur, off);
            let mut next: Option<ContainerInfo> = None;
            for ch in self.iter_from(&cur, pos, idx) {
                let cstart = ch.key.map_or(ch.value.start, |k| k.start);
                if off < cstart {
                    return Location { path, place: HitPlace::Structural };
                }
                if let Some(k) = ch.key {
                    if off < k.end {
                        path.push(ch);
                        return Location { path, place: HitPlace::Key };
                    }
                }
                if off < ch.value.start {
                    path.push(ch);
                    return Location { path, place: HitPlace::Structural };
                }
                if off < ch.value.end {
                    let is_cont = matches!(ch.kind, ValueKind::Object | ValueKind::Array);
                    let vstart = ch.value.start;
                    path.push(ch);
                    if is_cont {
                        next = Some(self.container(vstart));
                        break;
                    }
                    return Location { path, place: HitPlace::Value };
                }
            }
            match next {
                Some(n) => {
                    if off == n.start || (off + 1 == n.end && !n.truncated) {
                        return Location { path, place: HitPlace::Structural };
                    }
                    cur = n
                }
                None => return Location { path, place: HitPlace::Structural },
            }
        }
    }

    pub fn raw(&self, s: Span) -> &'a [u8] {
        &self.data[s.start as usize..s.end as usize]
    }

    /// Строка JSON (со скобками-кавычками) -> текст. Не больше `max_chars` символов.
    pub fn string_value(&self, s: Span, max_chars: usize) -> (String, bool) {
        let raw = self.raw(s);
        let inner = if raw.len() >= 2 && raw[0] == b'"' && raw[raw.len() - 1] == b'"' {
            &raw[1..raw.len() - 1]
        } else if !raw.is_empty() && raw[0] == b'"' {
            &raw[1..]
        } else {
            raw
        };
        unescape(inner, max_chars)
    }

    /// Короткое представление значения для строки дерева.
    pub fn preview(&self, ch: &Child, max_chars: usize) -> String {
        if self.idx.xml {
            let s = crate::xml::label(self, ch);
            return if s.chars().count() > max_chars { s.chars().take(max_chars).collect::<String>() + "…" } else { s };
        }
        match ch.kind {
            ValueKind::String => {
                let (s, cut) = self.string_value(ch.value, max_chars);
                format!("\"{}{}\"", s.replace('\n', "⏎"), if cut { "…" } else { "" })
            }
            ValueKind::Object | ValueKind::Array => {
                let c = self.container(ch.value.start);
                let (o, e) = if ch.kind == ValueKind::Object { ('{', '}') } else { ('[', ']') };
                format!("{o}{}{e}", c.child_count)
            }
            _ => {
                let raw = self.raw(ch.value);
                let mut s = String::from_utf8_lossy(&raw[..raw.len().min(max_chars)]).into_owned();
                if raw.len() > max_chars {
                    s.push('…');
                }
                s
            }
        }
    }

    pub fn key_text(&self, ch: &Child) -> Option<String> {
        if self.idx.xml {
            return ch.key.map(|_| crate::xml::name_text(self, ch));
        }
        ch.key.map(|k| self.string_value(k, 1000).0)
    }

    /// "$.users[48211].name"
    pub fn path_string(&self, path: &[Child]) -> String {
        if self.idx.xml {
            return crate::xml::path_string(self, path);
        }
        let mut s = String::from("$");
        let multi = self.idx.root.child_count > 1;
        for (i, ch) in path.iter().enumerate() {
            if i == 0 {
                if multi {
                    s.push_str(&format!("[{}]", ch.index));
                }
                continue;
            }
            match self.key_text(ch) {
                Some(k) => {
                    let ident = !k.is_empty()
                        && k.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                        && !k.chars().next().unwrap().is_ascii_digit();
                    if ident {
                        s.push('.');
                        s.push_str(&k);
                    } else {
                        s.push_str(&format!("[\"{}\"]", k.replace('\\', "\\\\").replace('"', "\\\"")));
                    }
                }
                None => s.push_str(&format!("[{}]", ch.index)),
            }
        }
        s
    }
}

pub struct ChildIter<'a> {
    v: View<'a>,
    kind: CKind,
    pos: usize,
    end: usize,
    idx: u64,
    done: bool,
}

impl<'a> ChildIter<'a> {
    fn ws(&mut self) {
        let d = self.v.data;
        while self.pos < self.end && is_ws(d[self.pos]) {
            self.pos += 1;
        }
    }
}

impl<'a> Iterator for ChildIter<'a> {
    type Item = Child;

    fn next(&mut self) -> Option<Child> {
        if self.done {
            return None;
        }
        let d = self.v.data;
        self.ws();
        if self.pos >= self.end || (self.kind != CKind::Document && matches!(d[self.pos], b'}' | b']')) {
            self.done = true;
            return None;
        }
        let key = if self.kind == CKind::Object {
            if d[self.pos] != b'"' {
                self.done = true;
                return None;
            }
            let ke = skip_string(&d[..self.end], self.pos).unwrap_or(self.end);
            let k = Span { start: self.pos as u64, end: ke as u64 };
            self.pos = ke;
            self.ws();
            if self.pos < self.end && d[self.pos] == b':' {
                self.pos += 1;
            }
            self.ws();
            Some(k)
        } else {
            None
        };
        let vs = self.pos;
        if vs >= self.end {
            self.done = true;
            // ключ без значения (обрыв файла) — показываем как Invalid
            return key.map(|k| {
                let c = Child { index: self.idx, key: Some(k), value: Span { start: vs as u64, end: vs as u64 }, kind: ValueKind::Invalid };
                self.idx += 1;
                c
            });
        }
        let kind = kind_of(d[vs]);
        let ve = (self.v.skip_value(vs as u64) as usize).min(self.end.max(vs + 1));
        self.pos = ve;
        self.ws();
        if self.pos < self.end && d[self.pos] == b',' {
            self.pos += 1;
        }
        let c = Child { index: self.idx, key, value: Span { start: vs as u64, end: ve as u64 }, kind };
        self.idx += 1;
        Some(c)
    }
}

/// Раскодирует тело JSON-строки (без кавычек).
pub fn unescape(inner: &[u8], max_chars: usize) -> (String, bool) {
    let mut out: Vec<u8> = Vec::with_capacity(inner.len().min(max_chars.saturating_mul(4).saturating_add(4)));
    let mut chars = 0usize;
    let mut i = 0usize;
    let n = inner.len();
    let hex4 = |s: &[u8]| -> Option<u32> {
        if s.len() < 4 {
            return None;
        }
        std::str::from_utf8(&s[..4]).ok().and_then(|t| u32::from_str_radix(t, 16).ok())
    };
    while i < n {
        let b = inner[i];
        if chars >= max_chars && b & 0xC0 != 0x80 {
            return (String::from_utf8_lossy(&out).into_owned(), true);
        }
        if b == b'\\' && i + 1 < n {
            let e = inner[i + 1];
            i += 2;
            let ch: Option<char> = match e {
                b'n' => Some('\n'),
                b't' => Some('\t'),
                b'r' => Some('\r'),
                b'b' => Some('\u{8}'),
                b'f' => Some('\u{c}'),
                b'u' => match hex4(&inner[i..]) {
                    Some(u) => {
                        i += 4;
                        if (0xD800..0xDC00).contains(&u) && inner[i..].starts_with(b"\\u") {
                            match hex4(&inner[i + 2..]) {
                                Some(l) if (0xDC00..0xE000).contains(&l) => {
                                    i += 6;
                                    char::from_u32(0x10000 + ((u - 0xD800) << 10) + (l - 0xDC00))
                                }
                                _ => Some('\u{FFFD}'),
                            }
                        } else {
                            Some(char::from_u32(u).unwrap_or('\u{FFFD}'))
                        }
                    }
                    None => Some('\u{FFFD}'),
                },
                other => Some(other as char),
            };
            if let Some(c) = ch {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                chars += 1;
            }
        } else {
            out.push(b);
            if b & 0xC0 != 0x80 {
                chars += 1;
            }
            i += 1;
        }
    }
    (String::from_utf8_lossy(&out).into_owned(), false)
}
