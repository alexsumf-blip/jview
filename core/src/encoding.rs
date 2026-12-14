//! Определение кодировки и перекодирование в UTF-8.

use encoding_rs::Encoding;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16LE,
    Utf16BE,
    Utf32LE,
    Utf32BE,
    /// windows-1251, KOI8-R, cp866, Shift_JIS и т.д.
    Legacy(&'static Encoding),
}

impl TextEncoding {
    pub fn name(&self) -> String {
        match self {
            TextEncoding::Utf8 => "UTF-8".into(),
            TextEncoding::Utf16LE => "UTF-16LE".into(),
            TextEncoding::Utf16BE => "UTF-16BE".into(),
            TextEncoding::Utf32LE => "UTF-32LE".into(),
            TextEncoding::Utf32BE => "UTF-32BE".into(),
            TextEncoding::Legacy(e) => e.name().into(),
        }
    }

    /// По имени: "utf-8", "utf-16le", "utf-32be", "windows-1251", "cp866", "koi8-r"...
    pub fn from_label(label: &str) -> Option<TextEncoding> {
        let l = label.trim().to_ascii_lowercase().replace('_', "-");
        match l.as_str() {
            "utf-32" | "utf-32le" | "utf32" | "utf32le" => return Some(TextEncoding::Utf32LE),
            "utf-32be" | "utf32be" => return Some(TextEncoding::Utf32BE),
            _ => {}
        }
        let e = Encoding::for_label(l.as_bytes())?;
        Some(Self::from_encoding(e))
    }

    fn from_encoding(e: &'static Encoding) -> TextEncoding {
        if e == encoding_rs::UTF_8 {
            TextEncoding::Utf8
        } else if e == encoding_rs::UTF_16LE {
            TextEncoding::Utf16LE
        } else if e == encoding_rs::UTF_16BE {
            TextEncoding::Utf16BE
        } else {
            TextEncoding::Legacy(e)
        }
    }

    pub fn needs_transcode(&self) -> bool {
        *self != TextEncoding::Utf8
    }
}

/// Кодировки для ручного выбора в интерфейсе.
pub const COMMON_LABELS: &[&str] = &[
    "UTF-8", "UTF-16LE", "UTF-16BE", "UTF-32LE", "UTF-32BE", "windows-1251", "KOI8-R", "KOI8-U", "IBM866",
    "ISO-8859-5", "windows-1252", "ISO-8859-1", "windows-1250", "windows-1257", "Shift_JIS", "EUC-JP", "GBK",
    "gb18030", "Big5", "EUC-KR",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectSource {
    Bom,
    /// По нулевым байтам в начале (UTF-16/32 без BOM).
    NullPattern,
    /// Из <?xml encoding="...">.
    Declaration,
    /// Весь файл — корректный UTF-8.
    ValidUtf8,
    /// Статистическая догадка.
    Guess,
    /// Выбрано пользователем.
    Override,
}

#[derive(Clone, Copy, Debug)]
pub struct Detected {
    pub encoding: TextEncoding,
    pub bom_len: usize,
    pub source: DetectSource,
}

fn bom(d: &[u8]) -> Option<(TextEncoding, usize)> {
    if d.starts_with(&[0xEF, 0xBB, 0xBF]) {
        Some((TextEncoding::Utf8, 3))
    } else if d.starts_with(&[0xFF, 0xFE, 0, 0]) {
        Some((TextEncoding::Utf32LE, 4))
    } else if d.starts_with(&[0, 0, 0xFE, 0xFF]) {
        Some((TextEncoding::Utf32BE, 4))
    } else if d.starts_with(&[0xFF, 0xFE]) {
        Some((TextEncoding::Utf16LE, 2))
    } else if d.starts_with(&[0xFE, 0xFF]) {
        Some((TextEncoding::Utf16BE, 2))
    } else {
        None
    }
}

fn null_pattern(d: &[u8]) -> Option<TextEncoding> {
    if d.len() >= 4 {
        match (d[0] == 0, d[1] == 0, d[2] == 0, d[3] == 0) {
            (true, true, true, false) => return Some(TextEncoding::Utf32BE),
            (false, true, true, true) => return Some(TextEncoding::Utf32LE),
            _ => {}
        }
    }
    if d.len() >= 2 {
        match (d[0] == 0, d[1] == 0) {
            (true, false) => return Some(TextEncoding::Utf16BE),
            (false, true) => return Some(TextEncoding::Utf16LE),
            _ => {}
        }
    }
    None
}

/// encoding="..." из XML-декларации.
fn xml_declaration(d: &[u8]) -> Option<TextEncoding> {
    let head = &d[..d.len().min(512)];
    let start = head.iter().position(|b| !b" \t\r\n".contains(b))?;
    let head = &head[start..];
    if !head.starts_with(b"<?xml") {
        return None;
    }
    let end = head.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&head[..end]).ok()?;
    let p = decl.find("encoding")?;
    let rest = decl[p + 8..].trim_start().strip_prefix('=')?.trim_start();
    let q = rest.chars().next()?;
    if q != '"' && q != '\'' {
        return None;
    }
    let val = &rest[1..];
    let val = &val[..val.find(q)?];
    TextEncoding::from_label(val)
}

/// Позиция первого некорректного байта UTF-8 (None — весь файл корректен).
pub fn first_invalid_utf8(d: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<usize> {
    const CHUNK: usize = 16 << 20;
    let mut pos = 0;
    while pos < d.len() {
        let end = (pos + CHUNK).min(d.len());
        match std::str::from_utf8(&d[pos..end]) {
            Ok(_) => pos = end,
            Err(e) => {
                if e.error_len().is_none() && end < d.len() {
                    // символ разрезан границей куска
                    pos += e.valid_up_to();
                } else {
                    return Some(pos + e.valid_up_to());
                }
            }
        }
        if !progress(pos as u64, d.len() as u64) {
            return None;
        }
    }
    None
}

/// Быстрые признаки: BOM, нулевые байты, XML-декларация. None — надо проверять весь файл.
pub fn detect_quick(d: &[u8]) -> Option<Detected> {
    if let Some((enc, n)) = bom(d) {
        return Some(Detected { encoding: enc, bom_len: n, source: DetectSource::Bom });
    }
    if let Some(enc) = null_pattern(d) {
        return Some(Detected { encoding: enc, bom_len: 0, source: DetectSource::NullPattern });
    }
    if let Some(enc) = xml_declaration(d) {
        return Some(Detected { encoding: enc, bom_len: 0, source: DetectSource::Declaration });
    }
    None
}

/// Определяет кодировку всего файла.
pub fn detect(d: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Detected {
    if let Some(q) = detect_quick(d) {
        return q;
    }
    match first_invalid_utf8(d, progress) {
        None => Detected { encoding: TextEncoding::Utf8, bom_len: 0, source: DetectSource::ValidUtf8 },
        Some(bad) => guess_legacy(d, bad),
    }
}

/// Файл не UTF-8 (первый плохой байт в `bad`) — угадываем старую кодировку.
pub fn guess_legacy(d: &[u8], bad: usize) -> Detected {
    // Кормим детектору начало файла и окрестность первого «плохого» байта.
    let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    let head = &d[..d.len().min(1 << 20)];
    det.feed(head, false);
    if bad > head.len() {
        let s = bad.saturating_sub(64 << 10);
        let e = (bad + (256 << 10)).min(d.len());
        det.feed(&d[s..e], false);
    }
    det.feed(&[], true);
    let enc = det.guess(None, chardetng::Utf8Detection::Deny);
    Detected { encoding: TextEncoding::from_encoding(enc), bom_len: 0, source: DetectSource::Guess }
}

/// Перекодирует `src` (без BOM) в UTF-8 и пишет в `out`.
pub fn transcode_to_utf8(
    src: &[u8],
    enc: TextEncoding,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> io::Result<bool> {
    const IN: usize = 1 << 20;
    let total = src.len() as u64;
    let mut buf = vec![0u8; IN * 4 + 16];
    match enc {
        TextEncoding::Utf8 => {
            out.write_all(src)?;
        }
        TextEncoding::Utf32LE | TextEncoding::Utf32BE => {
            let mut pos = 0;
            while pos < src.len() {
                let end = (pos + IN).min(src.len());
                let mut w = 0;
                let mut j = pos;
                while j + 4 <= end {
                    let b = [src[j], src[j + 1], src[j + 2], src[j + 3]];
                    let u = if enc == TextEncoding::Utf32LE { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) };
                    let c = char::from_u32(u).unwrap_or('\u{FFFD}');
                    w += c.encode_utf8(&mut buf[w..]).len();
                    j += 4;
                }
                if end == src.len() && j < end {
                    w += '\u{FFFD}'.encode_utf8(&mut buf[w..]).len();
                    j = end;
                }
                out.write_all(&buf[..w])?;
                pos = j;
                if !progress(pos as u64, total) {
                    return Ok(false);
                }
            }
        }
        _ => {
            let e: &'static Encoding = match enc {
                TextEncoding::Utf16LE => encoding_rs::UTF_16LE,
                TextEncoding::Utf16BE => encoding_rs::UTF_16BE,
                TextEncoding::Legacy(e) => e,
                _ => unreachable!(),
            };
            let mut dec = e.new_decoder_without_bom_handling();
            let mut pos = 0;
            loop {
                let end = (pos + IN).min(src.len());
                let last = end == src.len();
                let (_res, read, written, _) = dec.decode_to_utf8(&src[pos..end], &mut buf, last);
                out.write_all(&buf[..written])?;
                pos += read;
                if !progress(pos as u64, total) {
                    return Ok(false);
                }
                if last && pos >= src.len() {
                    break;
                }
            }
        }
    }
    Ok(true)
}
