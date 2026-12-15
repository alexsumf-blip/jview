//! Данные со страницы сайта (HTML).
//!
//! Страница переводится в JSON с разделами:
//! - `page` — заголовок, язык, канонический адрес;
//! - `json-ld` — каждый блок `<script type="application/ld+json">` отдельной веткой;
//! - `microdata` — элементы с `itemscope` / `itemprop`;
//! - `rdfa` — элементы с `typeof` / `property` (RDFa Lite);
//! - `open-graph`, `twitter`, `meta` — теги `<meta>`;
//! - `scripts` — JSON внутри `<script>`: `type="application/json"` (например
//!   `__NEXT_DATA__`, `__NUXT_DATA__`) и присваивания вида
//!   `window.__INITIAL_STATE__ = {…}` или `JSON.parse('…')`.
//!
//! Разбор упрощённый, но терпимый к ошибкам разметки: незакрытые теги,
//! комментарии, атрибуты без кавычек.

use std::io::Write;

use crate::convert::JsonOut;

type R = Result<(), String>;

/// Похоже на страницу HTML (по началу текста).
pub fn looks_like_html(data: &[u8]) -> bool {
    let d = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let start = d.iter().position(|b| !crate::index::is_ws(*b)).unwrap_or(d.len());
    let head: Vec<u8> = d[start..d.len().min(start + 512)].to_ascii_lowercase();
    let mut h: &[u8] = &head;
    // комментарии перед doctype
    while h.starts_with(b"<!--") {
        match memchr::memmem::find(h, b"-->") {
            Some(e) => {
                h = &h[e + 3..];
                let s = h.iter().position(|b| !crate::index::is_ws(*b)).unwrap_or(h.len());
                h = &h[s..];
            }
            None => return false,
        }
    }
    h.starts_with(b"<!doctype html") || h.starts_with(b"<html")
}

// ---------------------------------------------------------------- разбор тегов

struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
    closing: bool,
    self_closing: bool,
}

impl Tag {
    fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    fn has(&self, k: &str) -> bool {
        self.attrs.iter().any(|(n, _)| n == k)
    }
}

enum Tok<'a> {
    Text(&'a [u8]),
    Tag(Tag),
    /// Содержимое `<script>` целиком, с его тегом.
    Script(Tag, &'a [u8]),
}

struct Lexer<'a> {
    d: &'a [u8],
    i: usize,
    pending: Option<(Tag, &'a [u8])>,
}

impl<'a> Lexer<'a> {
    fn new(d: &'a [u8]) -> Self {
        Lexer { d, i: 0, pending: None }
    }

    /// Конец «сырого» содержимого (`</script`, `</style`…) без учёта регистра.
    fn find_end(&self, from: usize, name: &[u8]) -> usize {
        let d = self.d;
        let mut i = from;
        while let Some(p) = memchr::memmem::find(&d[i..], b"</") {
            let k = i + p + 2;
            if d.len() >= k + name.len() && d[k..k + name.len()].eq_ignore_ascii_case(name) {
                return i + p;
            }
            i = k;
        }
        d.len()
    }

    fn tag(&mut self) -> Option<Tag> {
        // self.i указывает на '<'
        let d = self.d;
        let mut i = self.i + 1;
        let closing = d.get(i) == Some(&b'/');
        if closing {
            i += 1;
        }
        let ns = i;
        while i < d.len() && (d[i].is_ascii_alphanumeric() || matches!(d[i], b'-' | b':' | b'_')) {
            i += 1;
        }
        if i == ns {
            return None;
        }
        let name = String::from_utf8_lossy(&d[ns..i]).to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            while i < d.len() && (crate::index::is_ws(d[i]) || d[i] == b'/') {
                if d[i] == b'/' {
                    self_closing = true;
                }
                i += 1;
            }
            if i >= d.len() {
                break;
            }
            if d[i] == b'>' {
                i += 1;
                break;
            }
            self_closing = false;
            let ks = i;
            while i < d.len() && !crate::index::is_ws(d[i]) && !matches!(d[i], b'=' | b'>' | b'/') {
                i += 1;
            }
            if i == ks {
                i += 1;
                continue;
            }
            let key = String::from_utf8_lossy(&d[ks..i]).to_ascii_lowercase();
            while i < d.len() && crate::index::is_ws(d[i]) {
                i += 1;
            }
            let mut val = String::new();
            if d.get(i) == Some(&b'=') {
                i += 1;
                while i < d.len() && crate::index::is_ws(d[i]) {
                    i += 1;
                }
                match d.get(i) {
                    Some(&q) if q == b'"' || q == b'\'' => {
                        let vs = i + 1;
                        let ve = memchr::memchr(q, &d[vs..]).map(|p| vs + p).unwrap_or(d.len());
                        val = decode(&d[vs..ve]);
                        i = (ve + 1).min(d.len());
                    }
                    _ => {
                        let vs = i;
                        while i < d.len() && !crate::index::is_ws(d[i]) && d[i] != b'>' {
                            i += 1;
                        }
                        val = decode(&d[vs..i]);
                    }
                }
            }
            attrs.push((key, val));
        }
        self.i = i;
        Some(Tag { name, attrs, closing, self_closing })
    }

    fn next(&mut self) -> Option<Tok<'a>> {
        if let Some((t, body)) = self.pending.take() {
            return Some(Tok::Script(t, body));
        }
        let d = self.d;
        loop {
            if self.i >= d.len() {
                return None;
            }
            if d[self.i] != b'<' {
                let s = self.i;
                let e = memchr::memchr(b'<', &d[s..]).map(|p| s + p).unwrap_or(d.len());
                self.i = e;
                return Some(Tok::Text(&d[s..e]));
            }
            let rest = &d[self.i..];
            if rest.starts_with(b"<!--") {
                self.i = memchr::memmem::find(&rest[4..], b"-->").map(|p| self.i + 4 + p + 3).unwrap_or(d.len());
                continue;
            }
            if rest.starts_with(b"<!") || rest.starts_with(b"<?") {
                self.i = memchr::memchr(b'>', rest).map(|p| self.i + p + 1).unwrap_or(d.len());
                continue;
            }
            let save = self.i;
            match self.tag() {
                Some(t) => {
                    if !t.closing && matches!(t.name.as_str(), "script" | "style" | "textarea" | "title") {
                        let s = self.i;
                        let e = self.find_end(s, t.name.as_bytes());
                        // пропустить закрывающий тег
                        self.i = memchr::memchr(b'>', &d[e..]).map(|p| e + p + 1).unwrap_or(d.len());
                        return Some(Tok::Script(t, &d[s..e]));
                    }
                    return Some(Tok::Tag(t));
                }
                None => {
                    self.i = save + 1;
                    return Some(Tok::Text(&d[save..save + 1]));
                }
            }
        }
    }
}

/// Сущности HTML (`&amp;`, `&#39;`, `&#x2014;`, частые именованные).
fn decode(s: &[u8]) -> String {
    let s = String::from_utf8_lossy(s);
    if !s.contains('&') {
        return s.into_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest: &str = &s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|e| e + 1).unwrap_or(rest.len());
        let name = &rest[1..end];
        let ch = if let Some(n) = name.strip_prefix('#') {
            let v = if let Some(h) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) { u32::from_str_radix(h, 16).ok() } else { n.parse().ok() };
            v.and_then(char::from_u32)
        } else {
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "hellip" => Some('…'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "bdquo" => Some('„'),
                "euro" => Some('€'),
                "bull" => Some('•'),
                "middot" => Some('·'),
                "deg" => Some('°'),
                "times" => Some('×'),
                _ => None,
            }
        };
        match ch {
            Some(c) if end > 1 => {
                out.push(c);
                rest = &rest[end..];
                if rest.starts_with(';') {
                    rest = &rest[1..];
                }
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Пробелы внутри текста — одним пробелом, по краям — убрать.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_void(name: &str) -> bool {
    matches!(name, "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "param" | "source" | "track" | "wbr")
}

// ---------------------------------------------------------------- микроданные и RDFa

enum Val {
    Str(String),
    Item(usize),
}

#[derive(Default)]
struct Item {
    ty: Option<String>,
    id: Option<String>,
    props: Vec<(String, Val)>,
    /// Вложенный (значение свойства другого элемента), а не самостоятельный.
    nested: bool,
}

struct Frame {
    name: String,
    /// Элемент открывает элемент данных: (микроданные?, номер).
    md_item: Option<usize>,
    rdfa_item: Option<usize>,
    /// Свойство, значение которого — текст элемента: (микроданные?, родитель, имена).
    text_prop: Vec<(bool, usize, Vec<String>)>,
    text_start: usize,
}

/// Значение свойства, если оно в атрибуте, а не в тексте элемента.
fn attr_value(t: &Tag, rdfa: bool) -> Option<String> {
    if rdfa {
        if let Some(c) = t.get("content") {
            return Some(c.to_string());
        }
        if let Some(r) = t.get("resource").or_else(|| t.get("href")).or_else(|| t.get("src")) {
            return Some(r.to_string());
        }
        if let Some(r) = t.get("datetime") {
            return Some(r.to_string());
        }
        return None;
    }
    let a = match t.name.as_str() {
        "meta" => "content",
        "audio" | "embed" | "iframe" | "img" | "source" | "track" | "video" => "src",
        "a" | "area" | "link" => "href",
        "object" => "data",
        "data" | "meter" => "value",
        "time" if t.has("datetime") => "datetime",
        _ => return t.get("content").map(str::to_string),
    };
    Some(t.get(a).unwrap_or("").to_string())
}

// ---------------------------------------------------------------- JSON в скриптах

/// Встроенный JSON: как есть, если правильный; иначе через JSON5
/// (комментарии, запятые в конце, ключи без кавычек). None — не JSON.
fn json_value(raw: &[u8]) -> Option<Vec<u8>> {
    let raw = trim(raw);
    let raw = raw.strip_prefix(b"<!--").unwrap_or(raw);
    let raw = raw.strip_suffix(b"-->").unwrap_or(raw);
    let raw = trim(raw);
    if raw.is_empty() {
        return None;
    }
    // строгая проверка: индекс терпит запятые в конце, serde_json — нет
    let ok = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).is_ok();
    if ok(raw) {
        return Some(raw.to_vec());
    }
    let mut out = Vec::new();
    match crate::convert::json5_to_json(raw, &mut out, &mut |_, _| true) {
        Ok(true) if ok(&out) => Some(out),
        _ => None,
    }
}

fn trim(b: &[u8]) -> &[u8] {
    let s = b.iter().position(|c| !crate::index::is_ws(*c)).unwrap_or(b.len());
    let e = b.iter().rposition(|c| !crate::index::is_ws(*c)).map(|e| e + 1).unwrap_or(s);
    &b[s..e]
}

/// Конец объекта или массива, начинающегося в `s` (с учётом строк JS).
fn balanced(d: &[u8], s: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = s;
    while i < d.len() {
        match d[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < d.len() && d[i] != q {
                    if d[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Строка JS в кавычках, начинающаяся в `s`: (текст, конец).
fn js_string(d: &[u8], s: usize) -> Option<(String, usize)> {
    let q = *d.get(s)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    let mut out = Vec::new();
    let mut i = s + 1;
    while i < d.len() {
        let c = d[i];
        if c == q {
            return Some((String::from_utf8_lossy(&out).into_owned(), i + 1));
        }
        if c == b'\\' {
            i += 1;
            let e = *d.get(i)?;
            match e {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'b' => out.push(8),
                b'f' => out.push(12),
                b'u' => {
                    let h = std::str::from_utf8(d.get(i + 1..i + 5)?).ok()?;
                    let mut cp = u32::from_str_radix(h, 16).ok()?;
                    i += 4;
                    // суррогатная пара
                    if (0xD800..0xDC00).contains(&cp) && d.get(i + 1..i + 3) == Some(b"\\u") {
                        if let Some(lo) = d.get(i + 3..i + 7).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok()) {
                            cp = 0x10000 + ((cp - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
                            i += 6;
                        }
                    }
                    let mut b = [0u8; 4];
                    out.extend_from_slice(char::from_u32(cp).unwrap_or('\u{fffd}').encode_utf8(&mut b).as_bytes());
                }
                b'x' => {
                    let h = std::str::from_utf8(d.get(i + 1..i + 3)?).ok()?;
                    let cp = u32::from_str_radix(h, 16).ok()?;
                    i += 2;
                    let mut b = [0u8; 4];
                    out.extend_from_slice(char::from_u32(cp).unwrap_or('\u{fffd}').encode_utf8(&mut b).as_bytes());
                }
                b'\n' => {}
                other => out.push(other),
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    None
}

/// Присваивания JSON в обычном скрипте: `window.X = {…}`, `var X = […]`,
/// `X = JSON.parse("…")`.
fn script_assignments(js: &[u8], out: &mut Vec<(String, Vec<u8>)>) {
    let mut i = 0;
    while let Some(p) = memchr::memchr(b'=', &js[i..]) {
        let eq = i + p;
        i = eq + 1;
        // не ==, =>, <=, >=, !=
        if matches!(js.get(eq + 1), Some(b'=') | Some(b'>')) || eq > 0 && matches!(js[eq - 1], b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'|' | b'&') {
            continue;
        }
        // имя слева: буквы, цифры, _ $ . [ ] " '
        let mut e = eq;
        while e > 0 && crate::index::is_ws(js[e - 1]) {
            e -= 1;
        }
        let mut s = e;
        while s > 0 && (js[s - 1].is_ascii_alphanumeric() || matches!(js[s - 1], b'_' | b'$' | b'.' | b'[' | b']' | b'"' | b'\'')) {
            s -= 1;
        }
        if s == e {
            continue;
        }
        let name = String::from_utf8_lossy(&js[s..e]).into_owned();
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let mut v = eq + 1;
        while v < js.len() && crate::index::is_ws(js[v]) {
            v += 1;
        }
        let value = match js.get(v) {
            Some(b'{') | Some(b'[') => match balanced(js, v) {
                Some(end) => {
                    let r = json_value(&js[v..end]);
                    if r.is_some() {
                        i = end;
                    }
                    r
                }
                None => None,
            },
            Some(b'J') if js[v..].starts_with(b"JSON.parse(") => {
                let mut k = v + 11;
                while k < js.len() && crate::index::is_ws(js[k]) {
                    k += 1;
                }
                js_string(js, k).and_then(|(text, end)| {
                    let r = json_value(text.as_bytes());
                    if r.is_some() {
                        i = end;
                    }
                    r
                })
            }
            _ => None,
        };
        // пустые {} и [] не интересны
        if let Some(val) = value.filter(|v| v.len() > 2) {
            out.push((name, val));
        }
    }
}

// ---------------------------------------------------------------- сборка

#[derive(Default)]
struct Page {
    title: Option<String>,
    lang: Option<String>,
    canonical: Option<String>,
    base: Option<String>,
    json_ld: Vec<Vec<u8>>,
    /// Блоки JSON-LD с ошибкой — текстом.
    json_ld_bad: Vec<String>,
    md: Vec<Item>,
    rdfa: Vec<Item>,
    og: Vec<(String, String)>,
    twitter: Vec<(String, String)>,
    meta: Vec<(String, String)>,
    scripts: Vec<(String, Vec<u8>)>,
}

fn add_prop(items: &mut [Item], parent: usize, names: &[String], v: impl Fn() -> Val) {
    for n in names {
        items[parent].props.push((n.clone(), v()));
    }
}

fn parse(d: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<Page> {
    let mut p = Page::default();
    let mut lx = Lexer::new(d);
    let mut stack: Vec<Frame> = Vec::new();
    let mut text = String::new();
    let mut collecting = 0usize;
    let mut script_n = 0usize;
    let mut steps = 0u32;
    while let Some(tok) = lx.next() {
        steps += 1;
        if steps % 4096 == 0 && !progress(lx.i as u64, d.len() as u64) {
            return None;
        }
        let tag = match tok {
            Tok::Text(t) => {
                if collecting > 0 {
                    text.push_str(&decode(t));
                }
                continue;
            }
            Tok::Script(t, body) => {
                match t.name.as_str() {
                    "title" => {
                        if p.title.is_none() && !stack.iter().any(|f| f.name == "svg") {
                            p.title = Some(squash(&decode(body)));
                        }
                        if collecting > 0 {
                            text.push_str(&decode(body));
                        }
                    }
                    "textarea" if collecting > 0 => text.push_str(&decode(body)),
                    "script" => {
                        let ty = t.get("type").unwrap_or("").trim().to_ascii_lowercase();
                        let ty = ty.split(';').next().unwrap_or("").trim().to_string();
                        if ty == "application/ld+json" {
                            match json_value(body) {
                                Some(v) => p.json_ld.push(v),
                                None if !trim(body).is_empty() => p.json_ld_bad.push(String::from_utf8_lossy(trim(body)).into_owned()),
                                None => {}
                            }
                        } else if ty.contains("json") {
                            script_n += 1;
                            if let Some(v) = json_value(body) {
                                let name = match t.get("id") {
                                    Some(id) if !id.is_empty() => format!("#{id}"),
                                    _ => format!("script {script_n} ({ty})"),
                                };
                                p.scripts.push((name, v));
                            }
                        } else if ty.is_empty() || ty.contains("javascript") || ty == "module" {
                            script_n += 1;
                            script_assignments(body, &mut p.scripts);
                        }
                    }
                    _ => {}
                }
                // <script itemprop> и т. п. — как обычный элемент без содержимого
                Tag { closing: false, self_closing: true, ..t }
            }
            Tok::Tag(t) => t,
        };

        if tag.closing {
            // закрыть до ближайшего такого же элемента
            if let Some(k) = stack.iter().rposition(|f| f.name == tag.name) {
                while stack.len() > k {
                    let f = stack.pop().unwrap();
                    close_frame(&mut p, f, &text, &mut collecting);
                }
                if collecting == 0 {
                    text.clear();
                }
            }
            continue;
        }

        match tag.name.as_str() {
            "html" => {
                if let Some(l) = tag.get("lang").or_else(|| tag.get("xml:lang")) {
                    p.lang = Some(l.to_string());
                }
            }
            "base" => p.base = p.base.take().or_else(|| tag.get("href").map(str::to_string)),
            "link" => {
                let rel = tag.get("rel").unwrap_or("").to_ascii_lowercase();
                if rel.split_whitespace().any(|r| r == "canonical") && p.canonical.is_none() {
                    p.canonical = tag.get("href").map(str::to_string);
                }
            }
            "meta" if !tag.has("itemprop") => {
                if let Some(c) = tag.get("content") {
                    let key = tag.get("property").or_else(|| tag.get("name")).or_else(|| tag.get("http-equiv"));
                    if let Some(k) = key.filter(|k| !k.is_empty()) {
                        let lk = k.to_ascii_lowercase();
                        let pair = (k.to_string(), c.to_string());
                        if ["og:", "article:", "book:", "profile:", "music:", "video:", "product:", "fb:", "al:"].iter().any(|pf| lk.starts_with(pf)) {
                            p.og.push(pair);
                        } else if lk.starts_with("twitter:") {
                            p.twitter.push(pair);
                        } else {
                            p.meta.push(pair);
                        }
                    }
                } else if let Some(cs) = tag.get("charset") {
                    p.meta.push(("charset".into(), cs.to_string()));
                }
            }
            _ => {}
        }

        // микроданные и RDFa
        let md_parent = stack.iter().rev().find_map(|f| f.md_item);
        let rdfa_parent = stack.iter().rev().find_map(|f| f.rdfa_item);
        let mut frame = Frame { name: tag.name.clone(), md_item: None, rdfa_item: None, text_prop: Vec::new(), text_start: text.len() };

        let md_props: Vec<String> = tag.get("itemprop").map(|s| s.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
        if tag.has("itemscope") {
            let id = p.md.len();
            p.md.push(Item {
                ty: tag.get("itemtype").filter(|s| !s.is_empty()).map(str::to_string),
                id: tag.get("itemid").map(str::to_string),
                props: Vec::new(),
                nested: !md_props.is_empty() && md_parent.is_some(),
            });
            if let (Some(par), false) = (md_parent, md_props.is_empty()) {
                add_prop(&mut p.md, par, &md_props, || Val::Item(id));
            }
            frame.md_item = Some(id);
        } else if let (Some(par), false) = (md_parent, md_props.is_empty()) {
            match attr_value(&tag, false) {
                Some(v) => add_prop(&mut p.md, par, &md_props, || Val::Str(v.clone())),
                None => frame.text_prop.push((true, par, md_props)),
            }
        }

        let r_props: Vec<String> = tag.get("property").filter(|_| tag.name != "meta" || rdfa_parent.is_some()).map(|s| s.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
        if let Some(ty) = tag.get("typeof") {
            let id = p.rdfa.len();
            p.rdfa.push(Item {
                ty: Some(ty.to_string()).filter(|s| !s.is_empty()),
                id: tag.get("resource").or_else(|| tag.get("about")).map(str::to_string),
                props: Vec::new(),
                nested: !r_props.is_empty() && rdfa_parent.is_some(),
            });
            if let (Some(par), false) = (rdfa_parent, r_props.is_empty()) {
                add_prop(&mut p.rdfa, par, &r_props, || Val::Item(id));
            }
            if let Some(v) = tag.get("vocab") {
                p.rdfa[id].props.insert(0, ("@vocab".into(), Val::Str(v.to_string())));
            }
            frame.rdfa_item = Some(id);
        } else if let (Some(par), false) = (rdfa_parent, r_props.is_empty()) {
            match attr_value(&tag, true) {
                Some(v) => add_prop(&mut p.rdfa, par, &r_props, || Val::Str(v.clone())),
                None => frame.text_prop.push((false, par, r_props)),
            }
        }

        if tag.self_closing || is_void(&tag.name) {
            // текста нет: пустое значение
            close_frame(&mut p, frame, &text, &mut 0);
        } else {
            if !frame.text_prop.is_empty() {
                collecting += 1;
            }
            stack.push(frame);
        }
    }
    while let Some(f) = stack.pop() {
        close_frame(&mut p, f, &text, &mut collecting);
    }
    Some(p)
}

fn close_frame(p: &mut Page, f: Frame, text: &str, collecting: &mut usize) {
    if f.text_prop.is_empty() {
        return;
    }
    *collecting = collecting.saturating_sub(1);
    let v = squash(text.get(f.text_start..).unwrap_or(""));
    for (md, par, names) in f.text_prop {
        let items = if md { &mut p.md } else { &mut p.rdfa };
        add_prop(items, par, &names, || Val::Str(v.clone()));
    }
}

fn write_item(w: &mut JsonOut, items: &[Item], i: usize, depth: usize) -> R {
    let it = &items[i];
    w.raw("{")?;
    let mut first = true;
    let key = |w: &mut JsonOut, k: &str, first: &mut bool| -> R {
        if !*first {
            w.raw(",")?;
        }
        *first = false;
        w.string(k)?;
        w.raw(":")
    };
    if let Some(t) = &it.ty {
        key(w, "@type", &mut first)?;
        w.string(t)?;
    }
    if let Some(t) = &it.id {
        key(w, "@id", &mut first)?;
        w.string(t)?;
    }
    // повторяющиеся свойства — массивом, в порядке первого появления
    let mut seen: Vec<&str> = Vec::new();
    for (n, _) in &it.props {
        if seen.contains(&n.as_str()) {
            continue;
        }
        seen.push(n);
        let vals: Vec<&Val> = it.props.iter().filter(|(k, _)| k == n).map(|(_, v)| v).collect();
        key(w, n, &mut first)?;
        if vals.len() > 1 {
            w.raw("[")?;
        }
        for (k, v) in vals.iter().enumerate() {
            if k > 0 {
                w.raw(",")?;
            }
            match v {
                Val::Str(s) => w.string(s)?,
                // защита от зацикливания на кривой разметке
                Val::Item(j) if *j > i && depth < 64 => write_item(w, items, *j, depth + 1)?,
                Val::Item(_) => w.raw("null")?,
            }
        }
        if vals.len() > 1 {
            w.raw("]")?;
        }
    }
    w.raw("}")
}

fn write_pairs(w: &mut JsonOut, pairs: &[(String, String)]) -> R {
    w.raw("{")?;
    let mut seen: Vec<&str> = Vec::new();
    for (n, _) in pairs {
        if seen.contains(&n.as_str()) {
            continue;
        }
        if !seen.is_empty() {
            w.raw(",")?;
        }
        seen.push(n);
        let vals: Vec<&String> = pairs.iter().filter(|(k, _)| k == n).map(|(_, v)| v).collect();
        w.string(n)?;
        w.raw(":")?;
        if vals.len() > 1 {
            w.raw("[")?;
            for (k, v) in vals.iter().enumerate() {
                if k > 0 {
                    w.raw(",")?;
                }
                w.string(v)?;
            }
            w.raw("]")?;
        } else {
            w.string(vals[0])?;
        }
    }
    w.raw("}")
}

/// Страница HTML → JSON. Ok(false) — отменено через `progress`.
pub fn to_json(d: &[u8], out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
    let Some(p) = parse(d, progress) else { return Ok(false) };
    write(&p, out)?;
    Ok(true)
}

fn write(p: &Page, out: &mut dyn Write) -> R {
    let mut w = JsonOut::new(out);
    let mut first = true;
    let mut section = |w: &mut JsonOut, name: &str| -> R {
        w.raw(if first { "{\n" } else { ",\n" })?;
        first = false;
        w.string(name)?;
        w.raw(": ")
    };

    section(&mut w, "page")?;
    let mut page = Vec::new();
    if let Some(t) = &p.title {
        page.push(("title".to_string(), t.clone()));
    }
    if let Some(t) = &p.lang {
        page.push(("lang".to_string(), t.clone()));
    }
    if let Some(t) = &p.canonical {
        page.push(("canonical".to_string(), t.clone()));
    }
    if let Some(t) = &p.base {
        page.push(("base".to_string(), t.clone()));
    }
    let found = [
        ("json-ld", p.json_ld.len() + p.json_ld_bad.len()),
        ("microdata", p.md.iter().filter(|i| !i.nested).count()),
        ("rdfa", p.rdfa.iter().filter(|i| !i.nested).count()),
        ("open-graph", p.og.len()),
        ("twitter", p.twitter.len()),
        ("meta", p.meta.len()),
        ("scripts", p.scripts.len()),
    ];
    let summary: Vec<String> = found.iter().filter(|(_, n)| *n > 0).map(|(k, n)| format!("{k}: {n}")).collect();
    page.push((
        "found".to_string(),
        if summary.is_empty() { crate::tr!("структурованих даних немає", "структурированных данных нет", "no structured data") } else { summary.join(", ") },
    ));
    write_pairs(&mut w, &page)?;

    if !p.json_ld.is_empty() || !p.json_ld_bad.is_empty() {
        section(&mut w, "json-ld")?;
        w.raw("[")?;
        let mut k = 0;
        for v in &p.json_ld {
            w.raw(if k == 0 { "\n" } else { ",\n" })?;
            k += 1;
            w.raw(std::str::from_utf8(v).unwrap_or("null"))?;
        }
        for s in &p.json_ld_bad {
            w.raw(if k == 0 { "\n" } else { ",\n" })?;
            k += 1;
            w.raw("{")?;
            w.string("@error")?;
            w.raw(":")?;
            w.string(&crate::tr!("блок JSON-LD з помилкою", "блок JSON-LD с ошибкой", "JSON-LD block with an error"))?;
            w.raw(",")?;
            w.string("text")?;
            w.raw(":")?;
            w.string(s)?;
            w.raw("}")?;
        }
        w.raw("]")?;
    }
    for (name, items) in [("microdata", &p.md), ("rdfa", &p.rdfa)] {
        if items.iter().all(|i| i.nested) {
            continue;
        }
        section(&mut w, name)?;
        w.raw("[")?;
        let mut k = 0;
        for (i, it) in items.iter().enumerate() {
            if it.nested {
                continue;
            }
            w.raw(if k == 0 { "\n" } else { ",\n" })?;
            k += 1;
            write_item(&mut w, items, i, 0)?;
        }
        w.raw("]")?;
    }
    for (name, pairs) in [("open-graph", &p.og), ("twitter", &p.twitter), ("meta", &p.meta)] {
        if !pairs.is_empty() {
            section(&mut w, name)?;
            write_pairs(&mut w, pairs)?;
        }
    }
    if !p.scripts.is_empty() {
        section(&mut w, "scripts")?;
        w.raw("{")?;
        let mut used: Vec<String> = Vec::new();
        for (k, (n, v)) in p.scripts.iter().enumerate() {
            // одинаковые имена — с номером
            let mut name = n.clone();
            let mut c = 2;
            while used.contains(&name) {
                name = format!("{n} ({c})");
                c += 1;
            }
            used.push(name.clone());
            w.raw(if k == 0 { "\n" } else { ",\n" })?;
            w.string(&name)?;
            w.raw(": ")?;
            w.raw(std::str::from_utf8(v).unwrap_or("null"))?;
        }
        w.raw("}")?;
    }
    w.raw("\n}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(html: &str) -> serde_json::Value {
        let mut out = Vec::new();
        assert!(to_json(html.as_bytes(), &mut out, &mut |_, _| true).unwrap());
        serde_json::from_slice(&out).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out)))
    }

    #[test]
    fn sniff() {
        assert!(looks_like_html(b"\xEF\xBB\xBF  <!DOCTYPE html><html>"));
        assert!(looks_like_html(b"<!-- x --><HTML lang=en>"));
        assert!(!looks_like_html(b"<?xml version=\"1.0\"?><root/>"));
    }

    #[test]
    fn entities() {
        assert_eq!(decode(b"a &amp; b &lt;&#39;&#x2014;&nbsp;&unknown; &"), "a & b <'—\u{a0}&unknown; &");
    }

    #[test]
    fn js_assignments() {
        let mut v = Vec::new();
        script_assignments(br#"var a = 1; window.__STATE__ = {"a": [1, 2], b: 'x'}; if (x == {}) {} self.d = JSON.parse("{\"k\":\"\\u0436\"}");"#, &mut v);
        let names: Vec<&str> = v.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["window.__STATE__", "self.d"]);
        let d: serde_json::Value = serde_json::from_slice(&v[1].1).unwrap();
        assert_eq!(d["k"], "ж");
    }

    #[test]
    fn page() {
        let v = conv(r#"<!doctype html><html lang="uk"><head><title>Тест &amp; ще</title>
            <meta property="og:title" content="OG">
            <meta name="twitter:card" content="summary">
            <meta name="description" content="Опис">
            <link rel="canonical" href="https://e.com/a">
            <script type="application/ld+json">{"@type":"Product","name":"A"}</script>
            <script type="application/ld+json">{"@type":"Organization",}</script>
            <script id="__NEXT_DATA__" type="application/json">{"props":{"x":1}}</script>
            </head><body>
            <div itemscope itemtype="https://schema.org/Product">
              <h1 itemprop="name">Чайник <b>X</b></h1>
              <img itemprop="image" src="/i.png">
              <div itemprop="offers" itemscope itemtype="https://schema.org/Offer">
                <meta itemprop="price" content="10"><span itemprop="priceCurrency">UAH</span>
              </div>
            </div>
            <div vocab="https://schema.org/" typeof="Person"><span property="name">Ann</span>
              <a property="url" href="https://ann.example">site</a></div>
            </body></html>"#);
        assert_eq!(v["page"]["title"], "Тест & ще");
        assert_eq!(v["page"]["lang"], "uk");
        assert_eq!(v["page"]["canonical"], "https://e.com/a");
        assert_eq!(v["json-ld"][0]["name"], "A");
        assert_eq!(v["json-ld"][1]["@type"], "Organization");
        assert_eq!(v["scripts"]["#__NEXT_DATA__"]["props"]["x"], 1);
        assert_eq!(v["open-graph"]["og:title"], "OG");
        assert_eq!(v["twitter"]["twitter:card"], "summary");
        assert_eq!(v["meta"]["description"], "Опис");
        let p = &v["microdata"][0];
        assert_eq!(p["@type"], "https://schema.org/Product");
        assert_eq!(p["name"], "Чайник X");
        assert_eq!(p["image"], "/i.png");
        assert_eq!(p["offers"]["price"], "10");
        assert_eq!(p["offers"]["priceCurrency"], "UAH");
        assert_eq!(v["microdata"].as_array().unwrap().len(), 1);
        assert_eq!(v["rdfa"][0]["@type"], "Person");
        assert_eq!(v["rdfa"][0]["@vocab"], "https://schema.org/");
        assert_eq!(v["rdfa"][0]["name"], "Ann");
        assert_eq!(v["rdfa"][0]["url"], "https://ann.example");
    }

    #[test]
    fn empty_page() {
        let v = conv("<html><body><p>Hi</body>");
        assert!(v["page"]["found"].is_string());
        assert!(v.get("json-ld").is_none());
    }
}
