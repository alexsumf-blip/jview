//! Переформатирование JSON «на лету» по сырым байтам (без разбора в дерево).

use memchr::memchr2;
use std::io::Write;

/// Куда пишет форматирование: в память (`Vec<u8>`) или в файл ([`WriteSink`]).
pub trait Sink {
    fn push(&mut self, b: u8);
    fn extend_from_slice(&mut self, s: &[u8]);
    /// Вызывается перед каждым шагом с текущей позицией во входе;
    /// true — остановиться (достигнут предел, ошибка записи или отмена).
    fn stop(&mut self, pos: usize) -> bool;
}

/// Вывод в память с ограничением размера.
pub struct VecSink<'a> {
    pub out: &'a mut Vec<u8>,
    pub max: usize,
}

impl Sink for VecSink<'_> {
    fn push(&mut self, b: u8) {
        self.out.push(b);
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        self.out.extend_from_slice(s);
    }
    fn stop(&mut self, _pos: usize) -> bool {
        self.out.len() >= self.max
    }
}

/// Потоковый вывод в `Write` с буфером, прогрессом и отменой.
/// После работы проверьте `error` и `cancelled`.
pub struct WriteSink<'a> {
    w: &'a mut dyn Write,
    buf: Vec<u8>,
    /// Смещение начала входа в документе (для прогресса).
    pub base: u64,
    pub total: u64,
    next_report: usize,
    progress: &'a mut dyn FnMut(u64, u64) -> bool,
    pub error: Option<std::io::Error>,
    pub cancelled: bool,
}

const SINK_BUF: usize = 1 << 20;
const SINK_REPORT: usize = 4 << 20;

impl<'a> WriteSink<'a> {
    pub fn new(w: &'a mut dyn Write, total: u64, progress: &'a mut dyn FnMut(u64, u64) -> bool) -> Self {
        WriteSink { w, buf: Vec::with_capacity(SINK_BUF + 4096), base: 0, total, next_report: 0, progress, error: None, cancelled: false }
    }

    fn drain(&mut self) {
        if self.error.is_none() && !self.buf.is_empty() {
            if let Err(e) = self.w.write_all(&self.buf) {
                self.error = Some(e);
            }
        }
        self.buf.clear();
    }

    /// Дописать остаток буфера. Ok(true) — всё записано, Ok(false) — отменено.
    pub fn finish(mut self) -> std::io::Result<bool> {
        self.drain();
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        if self.cancelled {
            return Ok(false);
        }
        self.w.flush()?;
        Ok(true)
    }

    /// Начать новый кусок входа (смещение `base` в документе).
    pub fn rebase(&mut self, base: u64) {
        self.base = base;
        self.next_report = 0;
    }
}

impl Sink for WriteSink<'_> {
    fn push(&mut self, b: u8) {
        self.buf.push(b);
        if self.buf.len() >= SINK_BUF {
            self.drain();
        }
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        if s.len() >= SINK_BUF {
            self.drain();
            if self.error.is_none() {
                if let Err(e) = self.w.write_all(s) {
                    self.error = Some(e);
                }
            }
            return;
        }
        self.buf.extend_from_slice(s);
        if self.buf.len() >= SINK_BUF {
            self.drain();
        }
    }
    fn stop(&mut self, pos: usize) -> bool {
        if pos >= self.next_report {
            self.next_report = pos + SINK_REPORT;
            if !(self.progress)(self.base + pos as u64, self.total) {
                self.cancelled = true;
            }
        }
        self.error.is_some() || self.cancelled
    }
}

/// Красивая печать `src` с отступом `indent`. Останавливается, когда вывод
/// достиг `max` байт; возвращает true, если результат обрезан.
pub fn pretty(src: &[u8], indent: &str, max: usize, out: &mut Vec<u8>) -> bool {
    pretty_ex(src, indent, max, false, out)
}

/// То же, что [`pretty`]; при `decode_unicode` коды `\uXXXX` в строках
/// заменяются буквами (см. [`decode_unicode_escapes`]).
pub fn pretty_ex(src: &[u8], indent: &str, max: usize, decode_unicode: bool, out: &mut Vec<u8>) -> bool {
    pretty_to_ex(src, indent, decode_unicode, &mut VecSink { out, max })
}

/// Красивая печать в любой [`Sink`]. Возвращает true, если остановлено раньше конца.
pub fn pretty_to(src: &[u8], indent: &str, out: &mut dyn Sink) -> bool {
    pretty_to_ex(src, indent, false, out)
}

/// [`pretty_to`] с раскодированием `\uXXXX` в строках.
pub fn pretty_to_ex(src: &[u8], indent: &str, decode_unicode: bool, out: &mut dyn Sink) -> bool {
    let mut depth = 0usize;
    let mut i = 0usize;
    let n = src.len();
    let nl = |out: &mut dyn Sink, depth: usize| {
        out.push(b'\n');
        for _ in 0..depth {
            out.extend_from_slice(indent.as_bytes());
        }
    };
    while i < n {
        if out.stop(i) {
            return true;
        }
        let c = src[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'"' => {
                let s = i;
                i += 1;
                loop {
                    match memchr2(b'"', b'\\', &src[i.min(n)..]) {
                        None => {
                            i = n;
                            break;
                        }
                        Some(k) => {
                            i += k;
                            if src[i] == b'"' {
                                i += 1;
                                break;
                            }
                            i += 2;
                        }
                    }
                }
                let e = i.min(n);
                if decode_unicode {
                    let mut tmp = Vec::with_capacity(e - s);
                    decode_unicode_escapes(&src[s..e], &mut tmp);
                    out.extend_from_slice(&tmp);
                } else {
                    out.extend_from_slice(&src[s..e]);
                }
            }
            b'{' | b'[' => {
                out.push(c);
                i += 1;
                let mut j = i;
                while j < n && matches!(src[j], b' ' | b'\t' | b'\r' | b'\n') {
                    j += 1;
                }
                if j < n && matches!(src[j], b'}' | b']') {
                    out.push(src[j]);
                    i = j + 1;
                } else {
                    depth += 1;
                    nl(out, depth);
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                nl(out, depth);
                out.push(c);
                i += 1;
            }
            b',' => {
                out.push(b',');
                nl(out, depth);
                i += 1;
            }
            b':' => {
                out.extend_from_slice(b": ");
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    false
}

/// Копирует строковый литерал JSON (с кавычками), заменяя `\uXXXX`
/// (и суррогатные пары) самими символами. Остальные escape-последовательности
/// не трогаются; управляющие символы, `"`, `\\` и одиночные суррогаты
/// остаются в виде кодов, чтобы текст оставался корректным JSON.
pub fn decode_unicode_escapes(s: &[u8], out: &mut Vec<u8>) {
    let hex4 = |t: &[u8]| -> Option<u32> {
        if t.len() < 4 || !t[..4].iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(std::str::from_utf8(&t[..4]).ok()?, 16).ok()
    };
    let n = s.len();
    let mut i = 0usize;
    while i < n {
        match memchr::memchr(b'\\', &s[i..]) {
            None => {
                out.extend_from_slice(&s[i..]);
                return;
            }
            Some(k) => {
                out.extend_from_slice(&s[i..i + k]);
                i += k;
            }
        }
        // s[i] == '\\'
        if i + 1 < n && s[i + 1] == b'u' {
            if let Some(u) = hex4(&s[i + 2..]) {
                let mut len = 6;
                let ch = if (0xD800..0xDC00).contains(&u) {
                    let rest = &s[i + 6..];
                    match (rest.starts_with(b"\\u"), rest.get(2..).and_then(hex4)) {
                        (true, Some(l)) if (0xDC00..0xE000).contains(&l) => {
                            len = 12;
                            char::from_u32(0x10000 + ((u - 0xD800) << 10) + (l - 0xDC00))
                        }
                        _ => None,
                    }
                } else if u < 0x20 || u == 0x22 || u == 0x5C || (0xDC00..0xE000).contains(&u) {
                    None
                } else {
                    char::from_u32(u)
                };
                if let Some(c) = ch {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                    i += len;
                    continue;
                }
            }
        }
        // любая другая последовательность — как есть (вместе со следующим байтом)
        let e = (i + 2).min(n);
        out.extend_from_slice(&s[i..e]);
        i = e;
    }
}

/// Минификация: убирает все пробелы вне строк.
pub fn minify(src: &[u8], out: &mut Vec<u8>) {
    minify_to(src, &mut VecSink { out, max: usize::MAX });
}

/// Минификация в любой [`Sink`]. Возвращает true, если остановлено раньше конца.
pub fn minify_to(src: &[u8], out: &mut dyn Sink) -> bool {
    let mut i = 0usize;
    let n = src.len();
    while i < n {
        if out.stop(i) {
            return true;
        }
        let c = src[i];
        if c == b'"' {
            let s = i;
            i += 1;
            loop {
                match memchr2(b'"', b'\\', &src[i.min(n)..]) {
                    None => {
                        i = n;
                        break;
                    }
                    Some(k) => {
                        i += k;
                        if src[i] == b'"' {
                            i += 1;
                            break;
                        }
                        i += 2;
                    }
                }
            }
            out.extend_from_slice(&src[s..i.min(n)]);
        } else if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        } else {
            // кусок без пробелов и кавычек — одним вызовом
            let s = i;
            while i < n && !matches!(src[i], b' ' | b'\t' | b'\r' | b'\n' | b'"') {
                i += 1;
            }
            out.extend_from_slice(&src[s..i]);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_and_minify() {
        let src = br#"{"a":[1,2,{}],"b":{"c":"x, y: [z]"},"d":[ ]}"#;
        let mut out = vec![];
        assert!(!pretty(src, "  ", usize::MAX, &mut out));
        let s = String::from_utf8(out).unwrap();
        assert_eq!(s, "{\n  \"a\": [\n    1,\n    2,\n    {}\n  ],\n  \"b\": {\n    \"c\": \"x, y: [z]\"\n  },\n  \"d\": []\n}");
        let mut m = vec![];
        minify(s.as_bytes(), &mut m);
        assert_eq!(m, br#"{"a":[1,2,{}],"b":{"c":"x, y: [z]"},"d":[]}"#);
    }

    fn dec(s: &str) -> String {
        let mut out = vec![];
        decode_unicode_escapes(s.as_bytes(), &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn decode_unicode() {
        assert_eq!(dec(r#""\u041f\u0440\u0438\u0432\u0435\u0442""#), "\"Привет\"");
        assert_eq!(dec(r#""a\u00e9b""#), "\"aéb\"");
        // суррогатная пара → эмодзи
        assert_eq!(dec(r#""\ud83d\ude00""#), "\"😀\"");
        // прочие escape и опасные коды остаются как есть
        assert_eq!(dec(r#""\n\t\"\\\u0022\u005c\u0001""#), r#""\n\t\"\\\u0022\u005c\u0001""#);
        // одиночные суррогаты и испорченные коды — как есть
        assert_eq!(dec(r#""\ud83d x \ude00 \u12 \uZZZZ""#), r#""\ud83d x \ude00 \u12 \uZZZZ""#);
        // `\\u0041` — это обратный слэш и текст «u0041», не код
        assert_eq!(dec(r#""\\u0041""#), r#""\\u0041""#);
        assert_eq!(dec(r#""\u0041\""#), r#""A\""#);
    }

    #[test]
    fn pretty_decodes_when_asked() {
        let src = br#"{"\u043a":["\u0434\u0430",1]}"#;
        let mut out = vec![];
        pretty_ex(src, " ", usize::MAX, true, &mut out);
        assert_eq!(String::from_utf8(out).unwrap(), "{\n \"к\": [\n  \"да\",\n  1\n ]\n}");
        let mut raw = vec![];
        pretty(src, " ", usize::MAX, &mut raw);
        assert!(String::from_utf8(raw).unwrap().contains(r#""\u043a""#));
    }
}
