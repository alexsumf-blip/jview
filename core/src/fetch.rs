//! Открытие по адресу (URL) и из буфера обмена: имя временного файла по адресу
//! и типу содержимого. Сама загрузка — средствами системы (WinINet на Windows,
//! HttpURLConnection на Android); сюда вынесено общее.

/// Похоже на адрес http(s)://…
pub fn is_url(s: &str) -> bool {
    let t = s.trim();
    let l = t.to_ascii_lowercase();
    (l.starts_with("http://") || l.starts_with("https://")) && !t.contains(char::is_whitespace) && t.len() > 10
}

/// Расширение по типу содержимого (заголовок Content-Type).
pub fn ext_for_content_type(ct: &str) -> Option<&'static str> {
    let ct = ct.to_ascii_lowercase();
    let ct = ct.split(';').next().unwrap_or("").trim().to_string();
    Some(match ct.as_str() {
        "text/html" | "application/xhtml+xml" => ".html",
        "application/x-ndjson" | "application/jsonl" | "application/json-seq" => ".ndjson",
        "text/csv" => ".csv",
        "text/tab-separated-values" => ".tsv",
        "application/toml" => ".toml",
        "application/gzip" | "application/x-gzip" => ".gz",
        "application/zip" => ".zip",
        c if c.contains("yaml") => ".yaml",
        c if c.ends_with("json") || c.ends_with("+json") || c.contains("json5") => ".json",
        c if c.ends_with("xml") || c.ends_with("+xml") => ".xml",
        _ => return None,
    })
}

/// Расширение по содержимому (для текста из буфера обмена и ответов без типа).
pub fn ext_for_content(head: &[u8]) -> &'static str {
    let start = head.iter().position(|b| !crate::index::is_ws(*b)).unwrap_or(head.len());
    let h = &head[start..head.len().min(start + 1024)];
    let lower: Vec<u8> = h.iter().map(|b| b.to_ascii_lowercase()).collect();
    if lower.starts_with(b"<!doctype html") || lower.starts_with(b"<html") || memchr::memmem::find(&lower, b"<head").is_some() {
        ".html"
    } else if h.first() == Some(&b'<') {
        ".xml"
    } else if matches!(h.first(), Some(b'{') | Some(b'[') | Some(b'"')) || h.starts_with(b"//") || h.starts_with(b"/*") {
        ".json"
    } else if h.starts_with(b"---") || h.starts_with(b"%YAML") || looks_like_yaml(h) {
        ".yaml"
    } else {
        ".json"
    }
}

/// Первая значимая строка вида «ключ: значение» или «- элемент».
fn looks_like_yaml(h: &[u8]) -> bool {
    let text = String::from_utf8_lossy(h);
    let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')) else { return false };
    line.starts_with("- ") || line.split_once(':').is_some_and(|(k, rest)| !k.is_empty() && !k.contains(['{', '[', '"', ' ']) && (rest.is_empty() || rest.starts_with(' ')))
}

/// Имя файла для загрузки: последний сегмент пути (без недопустимых символов);
/// если расширения нет — по типу содержимого или по самому содержимому.
pub fn file_name_for_url(url: &str, content_type: Option<&str>, head: &[u8]) -> String {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let after_host = no_query.splitn(4, '/').nth(3).unwrap_or("");
    let last = after_host.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");
    let last = percent_decode(last);
    let mut name: String = last.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).take(80).collect();
    if name.is_empty() {
        // https://example.com/ → example.com
        name = no_query.split('/').nth(2).unwrap_or("download").replace(':', "_");
    }
    let known = crate::convert::detect_by_name(&name).is_some()
        || [".json", ".jsonl", ".ndjson", ".geojson", ".xml", ".html", ".htm", ".gz", ".zip", ".txt", ".log"].iter().any(|e| name.to_ascii_lowercase().ends_with(e));
    if !known {
        let ext = content_type.and_then(ext_for_content_type).unwrap_or_else(|| ext_for_content(head));
        name.push_str(ext);
    }
    name
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------- обновления

/// Последний выпуск на GitHub (JSON с полем `tag_name`).
pub const RELEASES_API: &str = "https://api.github.com/repos/alexsumf-blip/jview/releases/latest";
/// Страница программы, где скачать новую версию.
pub const HOME_PAGE: &str = "https://diy-app.org/jview";

/// Номер версии из ответа GitHub: `"tag_name": "v0.5.1"` → `0.5.1`.
pub fn latest_version(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let tag = v.get("tag_name")?.as_str()?.trim();
    let tag = tag.strip_prefix('v').or_else(|| tag.strip_prefix('V')).unwrap_or(tag);
    (!tag.is_empty()).then(|| tag.to_string())
}

fn version_parts(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

/// `latest` новее `current` (сравнение по числам: 0.10.0 > 0.9.3).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (mut a, mut b) = (version_parts(latest), version_parts(current));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    !a.is_empty() && a > b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(file_name_for_url("https://api.example.com/v1/users.json?page=2", None, b""), "users.json");
        assert_eq!(file_name_for_url("https://example.com/", Some("text/html; charset=utf-8"), b""), "example.com.html");
        assert_eq!(file_name_for_url("https://example.com/api/items", Some("application/json"), b""), "items.json");
        assert_eq!(file_name_for_url("https://example.com/feed", None, b"<?xml version='1.0'?><rss/>"), "feed.xml");
        assert_eq!(file_name_for_url("https://example.com/%D0%B4%D0%B0%D0%BD%D1%96", None, b"{}"), "дані.json");
        assert!(is_url("https://x.org/a.json"));
        assert!(!is_url("{\"a\": 1}"));
        assert_eq!(ext_for_content(b"  name: x\nlist:\n  - 1"), ".yaml");
        assert_eq!(ext_for_content(b"<!DOCTYPE html><html>"), ".html");
        assert_eq!(latest_version(r#"{"tag_name": "v0.5.1", "name": "JView v0.5.1"}"#).as_deref(), Some("0.5.1"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("0.5.1", "0.5"));
        assert!(!is_newer("0.5.0", "0.5.0"));
        assert!(!is_newer("0.4.9", "0.5.0"));
        assert!(!is_newer("x", "0.5.0"));
        assert_eq!(ext_for_content(b"[1,2]"), ".json");
        assert_eq!(ext_for_content(b"a,b\n1,2"), ".json");
    }
}
