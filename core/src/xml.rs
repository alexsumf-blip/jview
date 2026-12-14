//! XML: однопроходный индексатор и ленивое чтение узлов.
//!
//! Устроено как для JSON: индексируются только «большие» элементы (>= BIG байт)
//! с контрольными точками; всё мелкое разбирается на лету.
//!
//! Дети элемента: сначала атрибуты (номера 0..a), затем содержимое — элементы,
//! непустой текст, CDATA, комментарии, инструкции обработки. Пробельный текст
//! между тегами не считается. На верхнем уровне пропускаются <?xml ...?> и <!DOCTYPE>.

use crate::index::{begin_child, close_frame, finish, BigContainer, CKind, Cancelled, Checkpoint, Frame, Index, Out, ParseError, REPORT_EVERY};
use crate::node::{Child, ContainerInfo, HitPlace, Location, Span, ValueKind, View};
use crate::tr;
use memchr::{memchr, memchr2, memmem};

#[inline]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t')
}

fn all_ws(s: &[u8]) -> bool {
    s.iter().all(|b| is_ws(*b))
}

#[inline]
fn is_name_end(b: u8) -> bool {
    is_ws(b) || matches!(b, b'>' | b'/' | b'=')
}

/// Найти `pat` начиная с `from`; вернуть позицию начала или None.
fn find(data: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    if from >= data.len() {
        return None;
    }
    memmem::find(&data[from..], pat).map(|k| from + k)
}

/// Конец <!DOCTYPE ...> с учётом внутреннего подмножества [ ... ].
fn skip_decl(data: &[u8], i: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut j = i + 2;
    while j < data.len() {
        match data[j] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            b'"' | b'\'' => {
                let q = data[j];
                j = memchr(q, &data[j + 1..]).map(|k| j + 1 + k)?;
            }
            b'>' if depth <= 0 => return Some(j + 1),
            _ => {}
        }
        j += 1;
    }
    None
}

/// Разобранный открывающий тег.
pub(crate) struct StartTag {
    pub name: Span,
    pub attrs: Vec<(Span, Span)>,
    /// Смещение сразу после '>'.
    pub end: usize,
    pub self_closing: bool,
}

/// Разбор открывающего тега с `<` в позиции `i` (до `limit`).
pub(crate) fn parse_start_tag(data: &[u8], i: usize, limit: usize) -> Option<StartTag> {
    let d = &data[..limit];
    let mut j = i + 1;
    let ns = j;
    while j < d.len() && !is_name_end(d[j]) {
        j += 1;
    }
    let name = Span { start: ns as u64, end: j as u64 };
    let mut attrs = Vec::new();
    loop {
        while j < d.len() && is_ws(d[j]) {
            j += 1;
        }
        if j >= d.len() {
            return None;
        }
        match d[j] {
            b'>' => return Some(StartTag { name, attrs, end: j + 1, self_closing: false }),
            b'/' => {
                if d.get(j + 1) == Some(&b'>') {
                    return Some(StartTag { name, attrs, end: j + 2, self_closing: true });
                }
                j += 1;
            }
            _ => {
                let an = j;
                while j < d.len() && !is_name_end(d[j]) {
                    j += 1;
                }
                let aname = Span { start: an as u64, end: j as u64 };
                while j < d.len() && is_ws(d[j]) {
                    j += 1;
                }
                if j < d.len() && d[j] == b'=' {
                    j += 1;
                    while j < d.len() && is_ws(d[j]) {
                        j += 1;
                    }
                    if j < d.len() && (d[j] == b'"' || d[j] == b'\'') {
                        let q = d[j];
                        let e = memchr(q, &d[j + 1..]).map(|k| j + 1 + k)?;
                        attrs.push((aname, Span { start: j as u64, end: e as u64 + 1 }));
                        j = e + 1;
                    } else {
                        // значение без кавычек (не по стандарту) — до пробела или '>'
                        let vs = j;
                        while j < d.len() && !is_ws(d[j]) && d[j] != b'>' {
                            j += 1;
                        }
                        attrs.push((aname, Span { start: vs as u64, end: j as u64 }));
                    }
                } else if aname.len() == 0 {
                    j += 1; // мусор — пропускаем символ
                } else {
                    attrs.push((aname, Span { start: aname.end, end: aname.end }));
                }
            }
        }
    }
}

/// Индекс XML-документа.
pub fn build(data: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Index, Cancelled> {
    let n = data.len();
    let total = n as u64;
    let mut stack: Vec<(Frame, Span)> = Vec::with_capacity(64);
    stack.push((Frame::new(0, CKind::Document, 0, 0), Span { start: 0, end: 0 }));
    let mut cps: Vec<Checkpoint> = Vec::new();
    let mut out = Out { containers: Vec::new(), checkpoints: Vec::new() };
    let mut error: Option<ParseError> = None;
    let mut max_depth = 0u32;
    let mut next_report = REPORT_EVERY;
    let mut i = 0usize;

    macro_rules! fail {
        ($msg:expr) => {{
            error = Some(ParseError { offset: i as u64, message: $msg });
            break;
        }};
    }

    while i < n {
        if i >= next_report {
            if !progress(i as u64, total) {
                return Err(Cancelled);
            }
            next_report = i + REPORT_EVERY;
        }
        let top = stack.len() - 1;
        if data[i] != b'<' {
            let e = memchr(b'<', &data[i..]).map_or(n, |k| i + k);
            if !all_ws(&data[i..e]) {
                begin_child(&mut stack[top].0, i as u64, &mut cps);
            }
            i = e;
            continue;
        }
        match data.get(i + 1) {
            Some(b'?') => {
                let Some(e) = find(data, i + 2, b"?>") else { fail!(tr!("незакрита інструкція <?…?>", "незакрытая инструкция <?…?>", "unterminated <?…?> instruction")) };
                let is_decl = data[i..].starts_with(b"<?xml") && data.get(i + 5).is_some_and(|b| is_ws(*b));
                if !(is_decl && top == 0) {
                    begin_child(&mut stack[top].0, i as u64, &mut cps);
                }
                i = e + 2;
            }
            Some(b'!') => {
                if data[i..].starts_with(b"<!--") {
                    let Some(e) = find(data, i + 4, b"-->") else { fail!(tr!("незакритий коментар", "незакрытый комментарий", "unterminated comment")) };
                    begin_child(&mut stack[top].0, i as u64, &mut cps);
                    i = e + 3;
                } else if data[i..].starts_with(b"<![CDATA[") {
                    let Some(e) = find(data, i + 9, b"]]>") else { fail!(tr!("незакритий CDATA", "незакрытый CDATA", "unterminated CDATA")) };
                    begin_child(&mut stack[top].0, i as u64, &mut cps);
                    i = e + 3;
                } else {
                    let Some(e) = skip_decl(data, i) else { fail!(tr!("незакрите оголошення <!…>", "незакрытое объявление <!…>", "unterminated <!…> declaration")) };
                    i = e;
                }
            }
            Some(b'/') => {
                let Some(gt) = memchr(b'>', &data[i..]).map(|k| i + k) else { fail!(tr!("незакритий тег", "незакрытый тег", "unterminated tag")) };
                if stack.len() == 1 {
                    fail!(tr!("зайвий закриваючий тег", "лишний закрывающий тег", "unexpected closing tag"));
                }
                let name = &data[i + 2..gt];
                let name = &name[..name.iter().position(|b| is_ws(*b)).unwrap_or(name.len())];
                let open = stack[top].1;
                if name != &data[open.start as usize..open.end as usize] {
                    let (got, want) = (String::from_utf8_lossy(name), String::from_utf8_lossy(&data[open.start as usize..open.end as usize]));
                    fail!(tr!(
                        "закриваючий тег </{got}> не відповідає <{want}>",
                        "закрывающий тег </{got}> не соответствует <{want}>",
                        "closing tag </{got}> does not match <{want}>"
                    ));
                }
                let (f, _) = stack.pop().unwrap();
                close_frame(f, gt as u64 + 1, false, &mut cps, &mut out);
                i = gt + 1;
            }
            Some(_) => {
                begin_child(&mut stack[top].0, i as u64, &mut cps);
                let Some(t) = parse_start_tag(data, i, n) else { fail!(tr!("незакритий тег", "незакрытый тег", "unterminated tag")) };
                if !t.self_closing {
                    let f = Frame::new(i as u64, CKind::Element, t.attrs.len() as u64, cps.len());
                    stack.push((f, t.name));
                    max_depth = max_depth.max(stack.len() as u32 - 1);
                }
                i = t.end;
            }
            None => fail!(tr!("неочікуваний кінець файлу", "неожиданный конец файла", "unexpected end of file")),
        }
    }

    if error.is_none() && stack.len() > 1 {
        error = Some(ParseError {
            offset: n as u64,
            message: tr!("неочікуваний кінець файлу (не закриті теги)", "неожиданный конец файла (не закрыты теги)", "unexpected end of file (unclosed tags)"),
        });
    }
    let limit = error.as_ref().map(|e| e.offset).unwrap_or(total);
    while stack.len() > 1 {
        let (f, _) = stack.pop().unwrap();
        close_frame(f, limit, true, &mut cps, &mut out);
    }
    let (rootf, _) = stack.pop().unwrap();
    let root: BigContainer = finish(rootf, limit, error.is_some(), &mut cps, &mut out);
    out.containers.sort_unstable_by_key(|c| c.start);
    out.containers.shrink_to_fit();
    out.checkpoints.shrink_to_fit();
    progress(total, total);
    Ok(Index { containers: out.containers, checkpoints: out.checkpoints, root, error, limit, max_depth, xml: true })
}

// ---------------- чтение узлов ----------------

/// Конец элемента, начинающегося в `pos` (`<name ...`).
pub(crate) fn skip_element(v: &View, pos: usize) -> usize {
    let lim = v.idx.limit as usize;
    if let Some(c) = v.idx.big_at(pos as u64) {
        return (c.end as usize).min(lim);
    }
    let d = &v.data[..lim];
    let Some(t) = parse_start_tag(d, pos, lim) else { return lim };
    if t.self_closing {
        return t.end;
    }
    let mut depth = 1u32;
    let mut j = t.end;
    while j < lim {
        let Some(k) = memchr(b'<', &d[j..]) else { return lim };
        j += k;
        match d.get(j + 1) {
            Some(b'/') => {
                let Some(gt) = memchr(b'>', &d[j..]) else { return lim };
                depth -= 1;
                j += gt + 1;
                if depth == 0 {
                    return j;
                }
            }
            Some(b'!') if d[j..].starts_with(b"<!--") => j = find(d, j + 4, b"-->").map_or(lim, |e| e + 3),
            Some(b'!') if d[j..].starts_with(b"<![CDATA[") => j = find(d, j + 9, b"]]>").map_or(lim, |e| e + 3),
            Some(b'!') => j = skip_decl(d, j).unwrap_or(lim),
            Some(b'?') => j = find(d, j + 2, b"?>").map_or(lim, |e| e + 2),
            Some(_) => match parse_start_tag(d, j, lim) {
                Some(t) => {
                    if !t.self_closing {
                        depth += 1;
                    }
                    j = t.end;
                }
                None => return lim,
            },
            None => return lim,
        }
    }
    lim
}

/// Итератор по содержимому (без атрибутов) начиная с `pos`.
pub(crate) struct ContentIter<'a> {
    v: View<'a>,
    pos: usize,
    end: usize,
    idx: u64,
    top_level: bool,
    done: bool,
}

impl<'a> Iterator for ContentIter<'a> {
    type Item = Child;
    fn next(&mut self) -> Option<Child> {
        let d = self.v.data;
        while !self.done && self.pos < self.end {
            let p = self.pos;
            if d[p] != b'<' {
                let e = memchr(b'<', &d[p..self.end]).map_or(self.end, |k| p + k);
                self.pos = e;
                let s = &d[p..e];
                if all_ws(s) {
                    continue;
                }
                let a = p + s.iter().position(|b| !is_ws(*b)).unwrap();
                let b = p + s.iter().rposition(|b| !is_ws(*b)).unwrap() + 1;
                return Some(self.child(None, a, b, ValueKind::Text));
            }
            let (kind, e) = match d.get(p + 1) {
                Some(b'/') => {
                    self.done = true;
                    return None;
                }
                Some(b'?') => {
                    let e = find(d, p + 2, b"?>").map_or(self.end, |e| e + 2);
                    let is_decl = d[p..].starts_with(b"<?xml") && d.get(p + 5).is_some_and(|b| is_ws(*b));
                    if is_decl && self.top_level {
                        self.pos = e;
                        continue;
                    }
                    (ValueKind::Pi, e)
                }
                Some(b'!') if d[p..].starts_with(b"<!--") => (ValueKind::Comment, find(d, p + 4, b"-->").map_or(self.end, |e| e + 3)),
                Some(b'!') if d[p..].starts_with(b"<![CDATA[") => (ValueKind::CData, find(d, p + 9, b"]]>").map_or(self.end, |e| e + 3)),
                Some(b'!') => {
                    self.pos = skip_decl(d, p).unwrap_or(self.end);
                    continue;
                }
                Some(_) => {
                    let e = skip_element(&self.v, p);
                    let name = parse_start_tag(d, p, self.end.max(p + 1)).map(|t| t.name);
                    self.pos = e.max(p + 1);
                    let mut ch = self.child(name, p, e, ValueKind::Element);
                    if ch.key.is_none() {
                        ch.key = Some(Span { start: p as u64 + 1, end: p as u64 + 1 });
                    }
                    return Some(ch);
                }
                None => {
                    self.done = true;
                    return None;
                }
            };
            self.pos = e.max(p + 1);
            return Some(self.child(None, p, e, kind));
        }
        None
    }
}

impl<'a> ContentIter<'a> {
    fn child(&mut self, key: Option<Span>, a: usize, b: usize, kind: ValueKind) -> Child {
        let c = Child { index: self.idx, key, value: Span { start: a as u64, end: b as u64 }, kind };
        self.idx += 1;
        c
    }
}

/// Атрибуты и позиция начала содержимого элемента (или документа).
fn head(v: &View, c: &ContainerInfo) -> (Vec<Child>, usize) {
    if c.kind == CKind::Document {
        return (Vec::new(), c.start as usize);
    }
    let lim = v.idx.limit as usize;
    match parse_start_tag(v.data, c.start as usize, lim) {
        Some(t) => {
            let attrs = t
                .attrs
                .iter()
                .enumerate()
                .map(|(i, (n, val))| Child { index: i as u64, key: Some(*n), value: *val, kind: ValueKind::Attribute })
                .collect();
            (attrs, if t.self_closing { c.end as usize } else { t.end })
        }
        None => (Vec::new(), lim),
    }
}

fn content_iter<'a>(v: &View<'a>, c: &ContainerInfo, pos: usize, idx: u64) -> ContentIter<'a> {
    let end = if c.kind == CKind::Document { v.idx.limit } else { c.end.min(v.idx.limit) } as usize;
    ContentIter { v: *v, pos, end, idx, top_level: c.kind == CKind::Document, done: false }
}

pub(crate) fn container(v: &View, pos: u64) -> ContainerInfo {
    if let Some(c) = v.idx.big_at(pos) {
        return ContainerInfo { start: c.start, end: c.end, kind: c.kind, child_count: c.child_count, truncated: c.truncated };
    }
    let end = skip_element(v, pos as usize) as u64;
    let mut info = ContainerInfo { start: pos, end, kind: CKind::Element, child_count: 0, truncated: end >= v.idx.limit };
    let (attrs, cs) = head(v, &info);
    let content = if cs < end as usize { content_iter(v, &info, cs, attrs.len() as u64).count() } else { 0 };
    info.child_count = (attrs.len() + content) as u64;
    info
}

/// Начало содержимого по контрольной точке: (позиция, номер ребёнка).
fn start_by<F: Fn(&Checkpoint) -> bool>(v: &View, c: &ContainerInfo, content_start: usize, first_idx: u64, pred: F) -> (usize, u64) {
    let big = if c.kind == CKind::Document { Some(&v.idx.root) } else { v.idx.big_at(c.start) };
    if let Some(b) = big {
        let cps = v.idx.cps(b);
        let k = cps.partition_point(|cp| pred(cp));
        if k > 0 {
            return (cps[k - 1].offset as usize, cps[k - 1].index);
        }
    }
    (content_start, first_idx)
}

pub(crate) fn children(v: &View, c: &ContainerInfo, from: u64, max: usize) -> Vec<Child> {
    let (attrs, cs) = head(v, c);
    let a = attrs.len() as u64;
    let mut out: Vec<Child> = attrs.into_iter().skip(from as usize).take(max).collect();
    if out.len() >= max || cs >= c.end.min(v.idx.limit) as usize && c.kind != CKind::Document {
        return out;
    }
    let from_c = from.max(a);
    let (pos, idx) = start_by(v, c, cs, a, |cp| cp.index <= from_c);
    let need = max - out.len();
    out.extend(content_iter(v, c, pos, idx).skip_while(|ch| ch.index < from_c).take(need));
    out
}

pub(crate) fn locate(v: &View, off: u64) -> Location {
    let mut path: Vec<Child> = Vec::new();
    let mut cur = v.root();
    loop {
        let (attrs, cs) = head(v, &cur);
        if cur.kind == CKind::Element {
            // внутри открывающего тега
            if (off as usize) < cs {
                if let Some(last) = path.last() {
                    if last.key.is_some_and(|k| off < k.end) {
                        return Location { path, place: HitPlace::Key };
                    }
                }
                for at in attrs {
                    let (k, val) = (at.key.unwrap(), at.value);
                    if off >= k.start && off < k.end {
                        path.push(at);
                        return Location { path, place: HitPlace::Key };
                    }
                    if off >= val.start && off < val.end.max(val.start + 1) {
                        path.push(at);
                        return Location { path, place: HitPlace::Value };
                    }
                }
                return Location { path, place: HitPlace::Structural };
            }
        }
        let (pos, idx) = start_by(v, &cur, cs, attrs.len() as u64, |cp| cp.offset <= off);
        let mut next = None;
        for ch in content_iter(v, &cur, pos, idx) {
            if off < ch.value.start {
                return Location { path, place: HitPlace::Structural };
            }
            if off < ch.value.end {
                let kind = ch.kind;
                let start = ch.value.start;
                path.push(ch);
                if kind == ValueKind::Element {
                    next = Some(container(v, start));
                    break;
                }
                return Location { path, place: if kind == ValueKind::Pi { HitPlace::Structural } else { HitPlace::Value } };
            }
        }
        match next {
            Some(n) => cur = n,
            None => return Location { path, place: HitPlace::Structural },
        }
    }
}

// ---------------- текст ----------------

/// Раскодировать сущности XML (&lt; &amp; &#123; &#x1F; ...). Не больше `max_chars` символов.
pub fn unescape(s: &[u8], max_chars: usize) -> (String, bool) {
    let mut out = String::with_capacity(s.len().min(max_chars.saturating_mul(4)));
    let text = String::from_utf8_lossy(s);
    let mut chars = 0usize;
    let mut rest: &str = &text;
    while let Some(p) = rest.find('&') {
        for ch in rest[..p].chars() {
            if chars >= max_chars {
                return (out, true);
            }
            out.push(ch);
            chars += 1;
        }
        rest = &rest[p..];
        // ';' ищем по байтам: срез строки посреди буквы недопустим
        let semi = rest.as_bytes()[..rest.len().min(12)].iter().position(|&b| b == b';');
        let ent = semi.map(|e| &rest[1..e]);
        let rep: Option<char> = match ent {
            Some("lt") => Some('<'),
            Some("gt") => Some('>'),
            Some("amp") => Some('&'),
            Some("quot") => Some('"'),
            Some("apos") => Some('\''),
            Some(e) if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            Some(e) if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        if chars >= max_chars {
            return (out, true);
        }
        match (rep, semi) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
        chars += 1;
    }
    for ch in rest.chars() {
        if chars >= max_chars {
            return (out, true);
        }
        out.push(ch);
        chars += 1;
    }
    (out, false)
}

fn collapse_ws(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            ws = true;
            continue;
        }
        if ws && !out.is_empty() {
            out.push(' ');
        }
        ws = false;
        if out.chars().count() >= max {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// Текст значения узла (атрибут, текст, CDATA, комментарий, PI).
pub(crate) fn node_text(v: &View, ch: &Child, max_chars: usize) -> (String, bool) {
    let raw = v.raw(ch.value);
    match ch.kind {
        ValueKind::Attribute => {
            let inner = if raw.len() >= 2 && matches!(raw[0], b'"' | b'\'') { &raw[1..raw.len() - 1] } else { raw };
            unescape(inner, max_chars)
        }
        ValueKind::Text => unescape(raw, max_chars),
        ValueKind::CData => {
            let inner = raw.strip_prefix(b"<![CDATA[").unwrap_or(raw);
            let inner = inner.strip_suffix(b"]]>").unwrap_or(inner);
            let s = String::from_utf8_lossy(inner);
            let cut = s.chars().count() > max_chars;
            (s.chars().take(max_chars).collect(), cut)
        }
        ValueKind::Comment => {
            let inner = raw.strip_prefix(b"<!--").unwrap_or(raw);
            let inner = inner.strip_suffix(b"-->").unwrap_or(inner);
            let s = String::from_utf8_lossy(inner).trim().to_string();
            let cut = s.chars().count() > max_chars;
            (s.chars().take(max_chars).collect(), cut)
        }
        _ => {
            let s = String::from_utf8_lossy(raw);
            let cut = s.chars().count() > max_chars;
            (s.chars().take(max_chars).collect(), cut)
        }
    }
}

pub(crate) fn name_text(v: &View, ch: &Child) -> String {
    ch.key.map(|k| String::from_utf8_lossy(v.raw(k)).into_owned()).unwrap_or_default()
}

/// Подпись узла в дереве.
pub(crate) fn label(v: &View, ch: &Child) -> String {
    match ch.kind {
        ValueKind::Element => {
            let name = name_text(v, ch);
            let c = container(v, ch.value.start);
            let (attrs, _) = head(v, &c);
            let mut s = name;
            for at in attrs.iter().take(3) {
                let (val, _) = node_text(v, at, 40);
                s.push_str(&format!(" {}=\"{}\"", name_text(v, at), collapse_ws(&val, 40)));
            }
            if attrs.len() > 3 {
                s.push_str(" …");
            }
            let content = c.child_count - attrs.len() as u64;
            if content == 1 {
                // единственный ребёнок — текст: показываем его сразу
                let kids = children(v, &c, attrs.len() as u64, 1);
                if let Some(t) = kids.first().filter(|k| matches!(k.kind, ValueKind::Text | ValueKind::CData)) {
                    let (txt, _) = node_text(v, t, 200);
                    return format!("{s}: {}", collapse_ws(&txt, 120));
                }
            }
            if content > 0 {
                s.push_str(&format!(" ({content})"));
            }
            s
        }
        ValueKind::Attribute => {
            let (val, _) = node_text(v, ch, 200);
            format!("@{}: \"{}\"", name_text(v, ch), collapse_ws(&val, 120))
        }
        ValueKind::Text => {
            let (t, _) = node_text(v, ch, 200);
            format!("\"{}\"", collapse_ws(&t, 120))
        }
        ValueKind::CData => {
            let (t, _) = node_text(v, ch, 200);
            format!("<![CDATA[{}]]>", collapse_ws(&t, 100))
        }
        ValueKind::Comment => {
            let (t, _) = node_text(v, ch, 200);
            format!("<!-- {} -->", collapse_ws(&t, 100))
        }
        _ => {
            let (t, _) = node_text(v, ch, 200);
            collapse_ws(&t, 120)
        }
    }
}

/// Номер элемента среди одноимённых соседей (с 1). Для огромных родителей,
/// где точный подсчёт потребовал бы просмотра многих мегабайт, берётся номер
/// среди всех соседей — в «массивах» одинаковых элементов это одно и то же.
fn same_name_position(v: &View, parent: &ContainerInfo, ch: &Child) -> u64 {
    let (attrs, cs) = head(v, parent);
    let a = attrs.len() as u64;
    if ch.value.start.saturating_sub(cs as u64) > (4 << 20) {
        return ch.index - a + 1;
    }
    let name = v.raw(ch.key.unwrap_or(Span { start: 0, end: 0 }));
    let mut k = 0;
    for sib in content_iter(v, parent, cs, a) {
        if sib.index > ch.index {
            break;
        }
        if sib.kind == ValueKind::Element && sib.key.is_some_and(|n| v.raw(n) == name) {
            k += 1;
        }
    }
    k.max(1)
}

/// Путь в стиле XPath: /catalog/book[3]/@id, /catalog/book[3]/title/text().
pub(crate) fn path_string(v: &View, path: &[Child]) -> String {
    let mut s = String::new();
    let mut parent = v.root();
    for ch in path {
        match ch.kind {
            ValueKind::Element => {
                let name = name_text(v, ch);
                if parent.kind == CKind::Document {
                    s.push_str(&format!("/{name}"));
                } else {
                    s.push_str(&format!("/{name}[{}]", same_name_position(v, &parent, ch)));
                }
                parent = container(v, ch.value.start);
            }
            ValueKind::Attribute => s.push_str(&format!("/@{}", name_text(v, ch))),
            ValueKind::Text | ValueKind::CData => s.push_str("/text()"),
            ValueKind::Comment => s.push_str("/comment()"),
            _ => s.push_str("/processing-instruction()"),
        }
    }
    if s.is_empty() {
        s.push('/');
    }
    s
}

/// Описание: «элемент, 2 атрибута, 5 вложенных, 1.2 КБ».
pub(crate) fn describe(v: &View, ch: &Child, size: String) -> String {
    match ch.kind {
        ValueKind::Element => {
            let c = container(v, ch.value.start);
            let (attrs, _) = head(v, &c);
            let (a, n) = (attrs.len(), c.child_count - attrs.len() as u64);
            tr!(
                "елемент, атрибутів: {a}, вкладених: {n}, {size}",
                "элемент, атрибутов: {a}, вложенных: {n}, {size}",
                "element, {a} attributes, {n} children, {size}"
            )
        }
        ValueKind::Attribute => tr!("атрибут, {size}", "атрибут, {size}", "attribute, {size}"),
        ValueKind::Text => tr!("текст, {size}", "текст, {size}", "text, {size}"),
        ValueKind::CData => tr!("CDATA, {size}", "CDATA, {size}", "CDATA, {size}"),
        ValueKind::Comment => tr!("коментар", "комментарий", "comment"),
        _ => tr!("інструкція обробки", "инструкция обработки", "processing instruction"),
    }
}

/// Красивая печать XML (отступы по вложенности). Возвращает true, если обрезано.
pub fn pretty(src: &[u8], indent: &str, max: usize, out: &mut Vec<u8>) -> bool {
    pretty_to(src, indent, true, &mut crate::format::VecSink { out, max })
}

/// Красивая печать в любой [`crate::format::Sink`]. `lines = false` — без переводов
/// строк и отступов (сжатый XML: убираются пробелы между тегами).
/// Возвращает true, если остановлено раньше конца.
pub fn pretty_to(src: &[u8], indent: &str, lines: bool, out: &mut dyn crate::format::Sink) -> bool {
    let n = src.len();
    let mut depth = 0usize;
    let mut i = 0usize;
    let mut inline_text = false; // текст сразу после открывающего тега
    let mut first = true;
    let nl = |out: &mut dyn crate::format::Sink, depth: usize, first: &mut bool| {
        if !lines {
            return;
        }
        if !*first {
            out.push(b'\n');
        }
        *first = false;
        for _ in 0..depth {
            out.extend_from_slice(indent.as_bytes());
        }
    };
    while i < n {
        if out.stop(i) {
            return true;
        }
        if src[i] != b'<' {
            let e = memchr(b'<', &src[i..]).map_or(n, |k| i + k);
            let t = &src[i..e];
            if !all_ws(t) {
                let a = t.iter().position(|b| !is_ws(*b)).unwrap();
                let b = t.iter().rposition(|b| !is_ws(*b)).unwrap() + 1;
                if !inline_text {
                    nl(out, depth, &mut first);
                }
                out.extend_from_slice(&t[a..b]);
            } else {
                inline_text = false;
            }
            i = e;
            continue;
        }
        let e = match src.get(i + 1) {
            Some(b'!') if src[i..].starts_with(b"<!--") => find(src, i + 4, b"-->").map_or(n, |e| e + 3),
            Some(b'!') if src[i..].starts_with(b"<![CDATA[") => find(src, i + 9, b"]]>").map_or(n, |e| e + 3),
            Some(b'!') => skip_decl(src, i).unwrap_or(n),
            Some(b'?') => find(src, i + 2, b"?>").map_or(n, |e| e + 2),
            Some(b'/') => memchr(b'>', &src[i..]).map_or(n, |k| i + k + 1),
            _ => parse_start_tag(src, i, n).map_or(n, |t| t.end),
        };
        let tag = &src[i..e];
        match src.get(i + 1) {
            Some(b'/') => {
                depth = depth.saturating_sub(1);
                let after_text = i > 0 && src[i - 1] != b'>' && inline_text;
                if !after_text {
                    nl(out, depth, &mut first);
                }
                out.extend_from_slice(tag);
                inline_text = false;
            }
            Some(b'!') | Some(b'?') => {
                nl(out, depth, &mut first);
                out.extend_from_slice(tag);
                inline_text = false;
            }
            _ => {
                nl(out, depth, &mut first);
                out.extend_from_slice(tag);
                let self_closing = tag.ends_with(b"/>");
                if !self_closing {
                    depth += 1;
                    // текст сразу после тега и до закрывающего — в одной строке
                    let next = memchr2(b'<', b'\n', &src[e..]).map(|k| e + k);
                    inline_text = matches!(next, Some(p) if src[p] == b'<' && src.get(p + 1) == Some(&b'/')) && e < n && src[e] != b'<';
                }
            }
        }
        i = e;
    }
    false
}
