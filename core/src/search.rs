//! Поиск по сырым байтам документа.
//!
//! Обычный (не regex) поиск находит текст и в «экранированном» виде:
//! "Привет" найдётся и как `Пр...` (так пишет, например, Python
//! json.dumps по умолчанию). Регистронезависимость работает и для кириллицы.

use crate::node::{HitPlace, Location, View};
use regex::bytes::{Regex, RegexBuilder};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Keys,
    Values,
    /// `pattern` — запрос JSONPath (для JSON) или XPath (для XML), см. [`crate::query`].
    Query,
}

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub scope: Scope,
    /// Остановиться после стольких совпадений (продолжить можно с `next_offset`).
    pub max_results: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions { pattern: String::new(), regex: false, case_sensitive: false, whole_word: false, scope: Scope::All, max_results: 10_000 }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub offset: u64,
    pub len: u64,
    /// Заполняется, если поиск ограничен ключами/значениями.
    pub location: Option<Location>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEnd {
    Finished,
    /// Достигнут max_results; продолжить с этого смещения.
    Limit(u64),
    Cancelled,
}

fn hex_ci(u: u16) -> String {
    format!("{:04x}", u)
        .chars()
        .map(|c| if c.is_ascii_alphabetic() { format!("[{}{}]", c, c.to_ascii_uppercase()) } else { c.to_string() })
        .collect()
}

fn char_pattern(ch: char, ci: bool) -> String {
    let mut vars = vec![ch];
    if ci {
        for s in [ch.to_lowercase().collect::<String>(), ch.to_uppercase().collect::<String>()] {
            let mut it = s.chars();
            if let (Some(v), None) = (it.next(), it.next()) {
                if !vars.contains(&v) {
                    vars.push(v);
                }
            }
        }
    }
    let mut alts: Vec<String> = Vec::new();
    for v in vars {
        alts.push(regex::escape(&v.to_string()));
        match v {
            '"' => alts.push(r#"\\""#.into()),
            '\\' => alts.push(r"\\\\".into()),
            '/' => alts.push(r"\\/".into()),
            '\n' => alts.push(r"\\n".into()),
            '\t' => alts.push(r"\\t".into()),
            _ => {}
        }
        if !v.is_ascii() || matches!(v, '"' | '<' | '>' | '&' | '\'' | '\\' | '/') {
            let mut b = [0u16; 2];
            let units = v.encode_utf16(&mut b);
            alts.push(units.iter().map(|u| format!(r"\\u{}", hex_ci(*u))).collect());
        }
    }
    if alts.len() == 1 {
        alts.pop().unwrap()
    } else {
        format!("(?:{})", alts.join("|"))
    }
}

pub fn build_regex(o: &SearchOptions) -> Result<Regex, String> {
    if o.pattern.is_empty() {
        return Err(crate::tr!("порожній запит", "пустой запрос", "empty query"));
    }
    let (mut pat, ci_flag) = if o.regex {
        (o.pattern.clone(), !o.case_sensitive)
    } else {
        (o.pattern.chars().map(|c| char_pattern(c, !o.case_sensitive)).collect::<String>(), false)
    };
    if o.whole_word {
        let is_w = |c: Option<char>| c.map_or(false, |c| c.is_alphanumeric() || c == '_');
        let (l, r) = if o.regex { (true, true) } else { (is_w(o.pattern.chars().next()), is_w(o.pattern.chars().last())) };
        pat = format!("{}(?:{}){}", if l { r"\b" } else { "" }, pat, if r { r"\b" } else { "" });
    }
    RegexBuilder::new(&pat)
        .case_insensitive(ci_flag)
        .size_limit(64 << 20)
        .dfa_size_limit(64 << 20)
        .build()
        .map_err(|e| e.to_string())
}

/// Проверить запрос до запуска: Ok или текст ошибки.
/// `xml` — открыт XML (запрос будет XPath, иначе JSONPath).
pub fn check(o: &SearchOptions, xml: bool) -> Result<(), String> {
    if o.scope == Scope::Query {
        crate::query::parse(&o.pattern, xml).map(|_| ())
    } else {
        build_regex(o).map(|_| ())
    }
}

/// Ищет от смещения `from`. Каждое совпадение отдаётся в `on_hit`.
/// Для `Scope::Query` выполняет запрос JSONPath / XPath (с начала документа).
pub fn search(
    v: &View,
    o: &SearchOptions,
    from: u64,
    progress: &mut dyn FnMut(u64, u64) -> bool,
    on_hit: &mut dyn FnMut(Hit),
) -> Result<SearchEnd, String> {
    if o.scope == Scope::Query {
        let q = crate::query::parse(&o.pattern, v.idx.xml)?;
        return Ok(crate::query::run(v, &q, o.max_results, progress, on_hit));
    }
    const CHUNK: usize = 32 << 20;
    const OVERLAP: usize = 64 << 10;
    let re = build_regex(o)?;
    let lim = v.idx.limit as usize;
    let data = &v.data[..lim];
    let mut pos = from as usize;
    let mut found = 0usize;
    while pos < lim {
        let wend = (pos + CHUNK + OVERLAP).min(lim);
        let cend = (pos + CHUNK).min(lim);
        for m in re.find_iter(&data[pos..wend]) {
            let s = pos + m.start();
            if s >= cend && wend < lim {
                break; // найдёт следующий кусок
            }
            if m.start() == m.end() {
                continue;
            }
            let location = if o.scope != Scope::All {
                let loc = v.locate(s as u64);
                let ok = match o.scope {
                    Scope::Keys => loc.place == HitPlace::Key,
                    Scope::Values => loc.place == HitPlace::Value,
                    Scope::All | Scope::Query => true,
                };
                if !ok {
                    continue;
                }
                Some(loc)
            } else {
                None
            };
            on_hit(Hit { offset: s as u64, len: (m.end() - m.start()) as u64, location });
            found += 1;
            if found >= o.max_results {
                return Ok(SearchEnd::Limit(s as u64 + 1));
            }
        }
        pos = cend;
        if !progress(pos as u64, lim as u64) {
            return Ok(SearchEnd::Cancelled);
        }
    }
    Ok(SearchEnd::Finished)
}
