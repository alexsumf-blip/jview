//! Поиск с заменой: проходит весь документ и пишет копию, в которой найденный
//! текст заменён. Меняются только строки JSON (ключи и/или значения) и текст
//! и значения атрибутов XML; остальное копируется байт в байт.
//!
//! Обычный поиск или регулярное выражение (в замене тогда работают `$1`,
//! `${name}`), с учётом регистра или без, целые слова — те же опции, что у поиска.

use crate::index::skip_string;
use crate::node::View;
use crate::search::{Scope, SearchOptions};
use memchr::memchr;
use regex::{NoExpand, Regex, RegexBuilder};
use std::borrow::Cow;
use std::io::Write;

#[derive(Clone, Debug)]
pub struct ReplaceOptions {
    /// Что искать (pattern, regex, регистр, слово, где: везде / ключи / значения).
    pub find: SearchOptions,
    /// На что заменить. При regex — с подстановками `$1`, `${name}`, `$$`.
    pub replacement: String,
}

/// Регулярное выражение для поиска в уже раскодированном тексте.
pub fn build(o: &SearchOptions) -> Result<Regex, String> {
    if o.pattern.is_empty() {
        return Err(crate::tr!("порожній запит", "пустой запрос", "empty query"));
    }
    if o.scope == Scope::Query {
        return Err(crate::tr!(
            "Заміна не працює із запитами JSONPath / XPath — виберіть «Скрізь», «Ключі» або «Значення».",
            "Замена не работает с запросами JSONPath / XPath — выберите «Везде», «Ключи» или «Значения».",
            "Replace doesn't work with JSONPath / XPath queries — choose Everywhere, Keys or Values."
        ));
    }
    let mut pat = if o.regex { o.pattern.clone() } else { regex::escape(&o.pattern) };
    if o.whole_word {
        let is_w = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let (l, r) = if o.regex { (true, true) } else { (is_w(o.pattern.chars().next()), is_w(o.pattern.chars().last())) };
        pat = format!("{}(?:{}){}", if l { r"\b" } else { "" }, pat, if r { r"\b" } else { "" });
    }
    RegexBuilder::new(&pat)
        .case_insensitive(!o.case_sensitive)
        .size_limit(64 << 20)
        .dfa_size_limit(64 << 20)
        .build()
        .map_err(|e| e.to_string())
}

/// Проверить опции до запуска.
pub fn check(o: &ReplaceOptions) -> Result<(), String> {
    build(&o.find).map(|_| ())
}

struct Replacer<'r> {
    re: Regex,
    rep: &'r str,
    expand: bool,
    count: u64,
}

impl Replacer<'_> {
    /// Заменённый текст или None, если совпадений нет.
    fn apply(&mut self, text: &str) -> Option<String> {
        let n = self.re.find_iter(text).count() as u64;
        if n == 0 {
            return None;
        }
        self.count += n;
        let out = if self.expand { self.re.replace_all(text, self.rep) } else { self.re.replace_all(text, NoExpand(self.rep)) };
        Some(out.into_owned())
    }
}

/// Записать в `out` документ с заменами. `head` — байты перед текстом (BOM),
/// пишутся как есть. Возвращает число замен; None — отменено через `progress`.
pub fn replace_all(
    v: &View,
    head: &[u8],
    o: &ReplaceOptions,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> std::io::Result<Option<u64>> {
    let re = build(&o.find).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut r = Replacer { re, rep: &o.replacement, expand: o.find.regex, count: 0 };
    out.write_all(head)?;
    let ok = if v.idx.xml { xml(v.data, o.find.scope, &mut r, out, progress)? } else { json(v.data, o.find.scope, &mut r, out, progress)? };
    out.flush()?;
    Ok(if ok { Some(r.count) } else { None })
}

const STEP: usize = 4 << 20;

fn as_str(b: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(b)
}

fn json(d: &[u8], scope: Scope, r: &mut Replacer, out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    let total = d.len() as u64;
    let (keys, values) = (scope != Scope::Values, scope != Scope::Keys);
    let mut copied = 0usize; // всё до этого места уже записано
    let mut i = 0usize;
    let mut next_report = STEP;
    while let Some(k) = memchr(b'"', &d[i..]) {
        let s = i + k;
        let Some(e) = skip_string(d, s) else { break };
        i = e;
        if e >= next_report {
            next_report = e + STEP;
            if !progress(e as u64, total) {
                return Ok(false);
            }
        }
        // ключ, если после строки идёт ':'
        let is_key = d[e..].iter().find(|b| !crate::index::is_ws(**b)) == Some(&b':');
        if (is_key && !keys) || (!is_key && !values) {
            continue;
        }
        let inner = &d[s + 1..e - 1];
        let text: Cow<str> = if memchr(b'\\', inner).is_some() { Cow::Owned(crate::node::unescape(inner, usize::MAX).0) } else { as_str(inner) };
        if let Some(new) = r.apply(&text) {
            out.write_all(&d[copied..s])?;
            out.write_all(serde_json::to_string(&new).unwrap().as_bytes())?;
            copied = e;
        }
    }
    out.write_all(&d[copied..])?;
    progress(total, total);
    Ok(true)
}

/// Конец конструкции, которая заканчивается `end` (позиция после неё).
fn find_end(d: &[u8], from: usize, end: &[u8]) -> usize {
    memchr::memmem::find(&d[from..], end).map_or(d.len(), |p| from + p + end.len())
}

/// Текст между тегами: заменить, если есть совпадение.
fn xml_text(d: &[u8], s: usize, e: usize, r: &mut Replacer, copied: &mut usize, out: &mut dyn Write) -> std::io::Result<()> {
    if s >= e {
        return Ok(());
    }
    let raw = &d[s..e];
    if raw.iter().all(|b| crate::index::is_ws(*b)) {
        return Ok(());
    }
    let text: Cow<str> = if memchr(b'&', raw).is_some() { Cow::Owned(crate::xml::unescape(raw, usize::MAX).0) } else { as_str(raw) };
    if let Some(new) = r.apply(&text) {
        out.write_all(&d[*copied..s])?;
        out.write_all(crate::edit::xml_escape(&new, None).as_bytes())?;
        *copied = e;
    }
    Ok(())
}

fn xml(d: &[u8], scope: Scope, r: &mut Replacer, out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    let total = d.len() as u64;
    let values = scope != Scope::Keys;
    if !values {
        // имена элементов и атрибутов не меняем: у элемента два тега, это делает «Переименовать»
        out.write_all(d)?;
        return Ok(true);
    }
    let mut copied = 0usize;
    let mut i = 0usize;
    let mut next_report = STEP;
    while i < d.len() {
        if i >= next_report {
            next_report = i + STEP;
            if !progress(i as u64, total) {
                return Ok(false);
            }
        }
        let lt = memchr(b'<', &d[i..]).map_or(d.len(), |k| i + k);
        xml_text(d, i, lt, r, &mut copied, out)?;
        if lt >= d.len() {
            break;
        }
        let rest = &d[lt..];
        if rest.starts_with(b"<!--") {
            i = find_end(d, lt + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            let e = find_end(d, lt + 9, b"]]>");
            let (cs, ce) = (lt + 9, e.saturating_sub(3).max(lt + 9));
            let text = as_str(&d[cs..ce]);
            if let Some(new) = r.apply(&text).filter(|n| !n.contains("]]>")) {
                out.write_all(&d[copied..cs])?;
                out.write_all(new.as_bytes())?;
                copied = ce;
            }
            i = e;
        } else if rest.starts_with(b"<?") {
            i = find_end(d, lt + 2, b"?>");
        } else if rest.starts_with(b"<!") {
            // DOCTYPE, возможно с внутренним подмножеством [...]
            let mut j = lt + 2;
            let mut depth = 0i32;
            while j < d.len() {
                match d[j] {
                    b'[' => depth += 1,
                    b']' => depth -= 1,
                    b'>' if depth <= 0 => break,
                    _ => {}
                }
                j += 1;
            }
            i = (j + 1).min(d.len());
        } else {
            // тег: значения атрибутов — в кавычках после '='
            let mut j = lt + 1;
            let mut after_eq = false;
            while j < d.len() && d[j] != b'>' {
                match d[j] {
                    b'=' => after_eq = true,
                    q @ (b'"' | b'\'') => {
                        let e = memchr(q, &d[j + 1..]).map_or(d.len(), |k| j + 1 + k);
                        if after_eq {
                            let raw = &d[j + 1..e];
                            let text: Cow<str> = if memchr(b'&', raw).is_some() { Cow::Owned(crate::xml::unescape(raw, usize::MAX).0) } else { as_str(raw) };
                            if let Some(new) = r.apply(&text) {
                                out.write_all(&d[copied..j + 1])?;
                                out.write_all(crate::edit::xml_escape(&new, Some(q)).as_bytes())?;
                                copied = e;
                            }
                        }
                        after_eq = false;
                        j = e;
                    }
                    b if !crate::index::is_ws(b) => after_eq = false,
                    _ => {}
                }
                j += 1;
            }
            i = (j + 1).min(d.len());
        }
    }
    out.write_all(&d[copied..])?;
    progress(total, total);
    Ok(true)
}
