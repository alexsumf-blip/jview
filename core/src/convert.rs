//! Другие форматы: YAML, TOML, JSON5/JSONC (JSON с комментариями).
//!
//! Такой файл при открытии переводится в JSON во временный файл (как при
//! перекодировании), а дальше показывается обычным деревом: поиск, запросы
//! JSONPath, проверка по схеме, сохранение в JSON — всё работает. Сам исходный
//! файл не меняется; правка в режиме редактирования для них недоступна.

use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// JSON5 и JSONC: комментарии, запятые в конце, ключи без кавычек…
    Json5,
    Yaml,
    Toml,
    /// Таблица CSV / TSV: массив объектов, ключи — из первой строки.
    Csv,
    /// Страница сайта: данные JSON-LD, микроданные, RDFa, Open Graph, JSON в скриптах.
    Html,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Json5 => "JSON5",
            Source::Yaml => "YAML",
            Source::Toml => "TOML",
            Source::Csv => "CSV",
            Source::Html => "HTML",
        }
    }
}

/// Формат по имени файла (`a.yaml`, `a.yml.gz`, `config.toml`, `tsconfig.jsonc`…).
pub fn detect_by_name(name: &str) -> Option<Source> {
    let n = name.to_ascii_lowercase();
    let n = n.strip_suffix(".gz").unwrap_or(&n);
    let ext = n.rsplit('.').next().unwrap_or("");
    match ext {
        "yaml" | "yml" => Some(Source::Yaml),
        "toml" => Some(Source::Toml),
        "json5" | "jsonc" => Some(Source::Json5),
        "csv" | "tsv" => Some(Source::Csv),
        "html" | "htm" => Some(Source::Html),
        _ => None,
    }
}

/// Формат по имени, а для файлов без понятного расширения — по началу текста
/// (`%YAML`, `---`).
pub fn detect(path: &Path, data: &[u8]) -> Option<Source> {
    if let Some(s) = path.file_name().and_then(|n| n.to_str()).and_then(detect_by_name) {
        return Some(s);
    }
    let head = &data[..data.len().min(64)];
    let start = head.iter().position(|b| !crate::index::is_ws(*b)).unwrap_or(head.len());
    let head = &head[start..];
    if head.starts_with(b"%YAML") || head.starts_with(b"---\n") || head.starts_with(b"---\r\n") || head.starts_with(b"--- ") {
        return Some(Source::Yaml);
    }
    if crate::html::looks_like_html(data) {
        return Some(Source::Html);
    }
    None
}

/// Ошибка разбора JSON в позиции `err` похожа на JSON5 / JSONC: комментарий,
/// запятая перед `}` `]`, одинарные кавычки, ключ без кавычек, `+1`, `.5`, `Infinity`.
pub fn looks_like_json5(data: &[u8], err: usize) -> bool {
    let at = |i: usize| data.get(i).copied().unwrap_or(0);
    // ближайший значимый символ в позиции ошибки и перед ней
    let mut i = err.min(data.len());
    while i < data.len() && crate::index::is_ws(at(i)) {
        i += 1;
    }
    let mut p = err.min(data.len());
    while p > 0 && crate::index::is_ws(at(p - 1)) {
        p -= 1;
    }
    let prev = if p > 0 { at(p - 1) } else { 0 };
    let c = at(i);
    matches!(c, b'/' | b'\'' | b'+' | b'.' | b'I' | b'N' | b'_' | b'$')
        || (matches!(c, b'}' | b']') && prev == b',')
        || (prev == b'/' || at(i.saturating_sub(1)) == b'/')
        || c.is_ascii_alphabetic()
        || c >= 0x80
}

fn err_at(data: &[u8], pos: usize, msg: &str) -> String {
    let line = data[..pos.min(data.len())].iter().filter(|&&b| b == b'\n').count() + 1;
    crate::tr!("рядок {line}: {msg}", "строка {line}: {msg}", "line {line}: {msg}")
}

/// Перевести текст (UTF-8) в JSON. Ok(false) — отменено через `progress`.
pub fn to_json(src: Source, data: &[u8], out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
    match src {
        Source::Json5 => json5_to_json(data, out, progress),
        Source::Csv => csv_to_json(data, out, progress),
        Source::Html => crate::html::to_json(data, out, progress),
        Source::Yaml => {
            let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
            let docs = yaml_rust2::YamlLoader::load_from_str(text).map_err(|e| {
                let m = e.marker();
                let line = m.line() + 1;
                let col = m.col() + 1;
                let info = e.info().to_string();
                crate::tr!("YAML, рядок {line}, позиція {col}: {info}", "YAML, строка {line}, позиция {col}: {info}", "YAML, line {line}, column {col}: {info}")
            })?;
            if !progress(data.len() as u64 / 2, data.len() as u64) {
                return Ok(false);
            }
            let mut w = JsonOut::new(out);
            // несколько документов (---) — несколько значений верхнего уровня, по строке на каждое
            for (i, d) in docs.iter().enumerate() {
                if i > 0 {
                    w.raw("\n")?;
                }
                w.yaml(d, 0)?;
            }
            w.raw("\n")?;
            Ok(true)
        }
        Source::Toml => {
            let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
            let t: toml::Table = text.parse().map_err(|e: toml::de::Error| {
                let msg = e.message().to_string();
                match e.span() {
                    Some(sp) => format!("TOML, {}", err_at(data, sp.start, &msg)),
                    None => format!("TOML: {msg}"),
                }
            })?;
            if !progress(data.len() as u64 / 2, data.len() as u64) {
                return Ok(false);
            }
            let mut w = JsonOut::new(out);
            w.toml_table(&t, 0)?;
            w.raw("\n")?;
            Ok(true)
        }
    }
}

/// Пишет JSON с отступами по два пробела.
pub(crate) struct JsonOut<'a> {
    w: &'a mut dyn Write,
}

type R = Result<(), String>;

impl<'a> JsonOut<'a> {
    pub(crate) fn new(w: &'a mut dyn Write) -> Self {
        JsonOut { w }
    }

    pub(crate) fn raw(&mut self, s: &str) -> R {
        self.w.write_all(s.as_bytes()).map_err(|e| e.to_string())
    }

    pub(crate) fn string(&mut self, s: &str) -> R {
        let q = serde_json::to_string(s).unwrap();
        self.raw(&q)
    }

    fn indent(&mut self, depth: usize) -> R {
        self.raw("\n")?;
        for _ in 0..depth {
            self.raw("  ")?;
        }
        Ok(())
    }

    /// Число с плавающей точкой; бесконечность и NaN в JSON не бывают — пишем строкой.
    pub(crate) fn float(&mut self, f: f64) -> R {
        if f.is_finite() {
            let s = serde_json::Number::from_f64(f).map(|n| n.to_string()).unwrap_or_else(|| "0".into());
            self.raw(&s)
        } else {
            self.string(if f.is_nan() { "NaN" } else if f > 0.0 { "Infinity" } else { "-Infinity" })
        }
    }

    /// Начать объект / массив; `items` — есть ли элементы.
    pub(crate) fn seq<T>(&mut self, open: &str, close: &str, items: impl ExactSizeIterator<Item = T>, depth: usize, mut each: impl FnMut(&mut Self, T) -> R) -> R {
        if items.len() == 0 {
            self.raw(open)?;
            return self.raw(close);
        }
        self.raw(open)?;
        for (i, it) in items.enumerate() {
            if i > 0 {
                self.raw(",")?;
            }
            self.indent(depth + 1)?;
            each(self, it)?;
        }
        self.indent(depth)?;
        self.raw(close)
    }

    fn yaml(&mut self, y: &yaml_rust2::Yaml, depth: usize) -> R {
        use yaml_rust2::Yaml;
        match y {
            Yaml::Real(s) => match s.parse::<f64>() {
                Ok(f) => self.float(f),
                Err(_) => match s.trim_start_matches('+').to_ascii_lowercase().as_str() {
                    ".inf" => self.string("Infinity"),
                    "-.inf" => self.string("-Infinity"),
                    ".nan" => self.string("NaN"),
                    _ => self.string(s),
                },
            },
            Yaml::Integer(i) => self.raw(&i.to_string()),
            Yaml::String(s) => self.string(s),
            Yaml::Boolean(b) => self.raw(if *b { "true" } else { "false" }),
            Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => self.raw("null"),
            Yaml::Array(a) => self.seq("[", "]", a.iter(), depth, |w, v| w.yaml(v, depth + 1)),
            Yaml::Hash(h) => self.seq("{", "}", h.iter(), depth, |w, (k, v)| {
                w.string(&yaml_key(k))?;
                w.raw(": ")?;
                w.yaml(v, depth + 1)
            }),
        }
    }

    fn toml_value(&mut self, v: &toml::Value, depth: usize) -> R {
        match v {
            toml::Value::String(s) => self.string(s),
            toml::Value::Integer(i) => self.raw(&i.to_string()),
            toml::Value::Float(f) => self.float(*f),
            toml::Value::Boolean(b) => self.raw(if *b { "true" } else { "false" }),
            toml::Value::Datetime(d) => self.string(&d.to_string()),
            toml::Value::Array(a) => self.seq("[", "]", a.iter(), depth, |w, v| w.toml_value(v, depth + 1)),
            toml::Value::Table(t) => self.toml_table(t, depth),
        }
    }

    fn toml_table(&mut self, t: &toml::Table, depth: usize) -> R {
        self.seq("{", "}", t.iter(), depth, |w, (k, v)| {
            w.string(k)?;
            w.raw(": ")?;
            w.toml_value(v, depth + 1)
        })
    }
}

/// Ключ YAML строкой (ключом может быть и число, и даже список).
fn yaml_key(k: &yaml_rust2::Yaml) -> String {
    use yaml_rust2::Yaml;
    match k {
        Yaml::String(s) | Yaml::Real(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => "null".into(),
        other => {
            let mut buf = Vec::new();
            let _ = JsonOut::new(&mut buf).yaml(other, 0);
            String::from_utf8_lossy(&buf).split_whitespace().collect::<Vec<_>>().join(" ")
        }
    }
}

// ---------- JSON5 / JSONC → JSON (потоком, без загрузки в память) ----------

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '\u{200c}' || c == '\u{200d}'
}

/// JSON5 (и JSONC) в обычный JSON: убирает комментарии и запятые перед `}` `]`,
/// берёт ключи без кавычек и строки в одинарных кавычках в двойные, переводит
/// шестнадцатеричные числа, `+1`, `.5`, `5.`, `Infinity`, `NaN`.
pub fn json5_to_json(d: &[u8], out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut w = std::io::BufWriter::with_capacity(1 << 20, out);
    let n = d.len();
    let total = n as u64;
    let mut i = 0usize;
    let mut pending_comma = false;
    let mut next_report = 4 << 20;
    // ожидается ли сейчас ключ объекта (после '{' или ',' внутри объекта)
    let mut stack: Vec<u8> = Vec::new();
    let mut expect_key = false;
    macro_rules! emit {
        ($b:expr) => {{
            if pending_comma {
                w.write_all(b",").map_err(io)?;
                pending_comma = false;
            }
            w.write_all($b).map_err(io)?;
        }};
    }
    while i < n {
        if i >= next_report {
            next_report = i + (4 << 20);
            if !progress(i as u64, total) {
                return Ok(false);
            }
        }
        let b = d[i];
        match b {
            b' ' | b'\t' | b'\r' | b'\n' => {
                w.write_all(&d[i..i + 1]).map_err(io)?;
                i += 1;
            }
            b'/' if d.get(i + 1) == Some(&b'/') => {
                while i < n && d[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if d.get(i + 1) == Some(&b'*') => {
                let e = memchr::memmem::find(&d[i + 2..], b"*/").ok_or_else(|| err_at(d, i, &crate::tr!("незакритий коментар", "незакрытый комментарий", "unclosed comment")))?;
                // переводы строк из комментария оставляем: номера строк почти совпадут
                for _ in d[i..i + 2 + e + 2].iter().filter(|&&c| c == b'\n') {
                    w.write_all(b"\n").map_err(io)?;
                }
                i += 2 + e + 2;
            }
            b',' => {
                if pending_comma {
                    return Err(err_at(d, i, &crate::tr!("дві коми поспіль", "две запятые подряд", "two commas in a row")));
                }
                pending_comma = true;
                expect_key = stack.last() == Some(&b'{');
                i += 1;
            }
            b'}' | b']' => {
                pending_comma = false; // запятая в конце — убираем
                stack.pop();
                w.write_all(&d[i..i + 1]).map_err(io)?;
                expect_key = false;
                i += 1;
            }
            b'{' | b'[' => {
                emit!(&d[i..i + 1]);
                stack.push(b);
                expect_key = b == b'{';
                i += 1;
            }
            b':' => {
                emit!(b":");
                expect_key = false;
                i += 1;
            }
            b'"' | b'\'' => {
                let (s, e) = read_string(d, i)?;
                emit!(serde_json::to_string(&s).unwrap().as_bytes());
                i = e;
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let start = i;
                let mut j = i;
                if d[j] == b'+' || d[j] == b'-' {
                    j += 1;
                }
                let neg = d[start] == b'-';
                if d[j..].starts_with(b"Infinity") {
                    emit!(if neg { b"\"-Infinity\"" } else { b"\"Infinity\"" });
                    i = j + 8;
                    continue;
                }
                if d[j..].starts_with(b"NaN") {
                    emit!(b"\"NaN\"");
                    i = j + 3;
                    continue;
                }
                while j < n && (d[j].is_ascii_alphanumeric() || matches!(d[j], b'.' | b'+' | b'-' | b'_')) {
                    // знак допустим только после e/E
                    if matches!(d[j], b'+' | b'-') && !matches!(d[j - 1], b'e' | b'E') {
                        break;
                    }
                    j += 1;
                }
                let text = std::str::from_utf8(&d[start..j]).unwrap_or("");
                let num = json5_number(text).ok_or_else(|| err_at(d, start, &crate::tr!("неправильне число {text}", "неправильное число {text}", "bad number {text}")))?;
                emit!(num.as_bytes());
                i = j;
            }
            _ => {
                // слово: true/false/null/Infinity/NaN или ключ без кавычек
                let rest = std::str::from_utf8(&d[i..n.min(i + 256)]).unwrap_or_else(|e| std::str::from_utf8(&d[i..i + e.valid_up_to()]).unwrap_or(""));
                let c = rest.chars().next().unwrap_or('\u{fffd}');
                if !is_ident_start(c) && c != '\\' {
                    return Err(err_at(d, i, &crate::tr!("неочікуваний символ «{c}»", "неожиданный символ «{c}»", "unexpected character '{c}'")));
                }
                // слово целиком (может быть длиннее 256 байт — дочитываем)
                let mut j = i;
                while j < n {
                    let s = std::str::from_utf8(&d[j..n.min(j + 4)]).unwrap_or_else(|e| std::str::from_utf8(&d[j..j + e.valid_up_to()]).unwrap_or(""));
                    match s.chars().next() {
                        Some(ch) if is_ident_char(ch) => j += ch.len_utf8(),
                        _ => break,
                    }
                }
                let word = std::str::from_utf8(&d[i..j]).unwrap_or("");
                if expect_key {
                    emit!(serde_json::to_string(word).unwrap().as_bytes());
                } else {
                    match word {
                        "true" | "false" | "null" => emit!(word.as_bytes()),
                        "Infinity" => emit!(b"\"Infinity\""),
                        "NaN" => emit!(b"\"NaN\""),
                        _ => return Err(err_at(d, i, &crate::tr!("неочікуване слово «{word}»", "неожиданное слово «{word}»", "unexpected word '{word}'"))),
                    }
                }
                i = j.max(i + 1);
            }
        }
    }
    w.write_all(b"\n").map_err(io)?;
    w.flush().map_err(io)?;
    progress(total, total);
    Ok(true)
}

/// Строка JSON5 в одинарных или двойных кавычках: (текст, позиция после неё).
fn read_string(d: &[u8], start: usize) -> Result<(String, usize), String> {
    let q = d[start];
    let mut out: Vec<u8> = Vec::new();
    let mut i = start + 1;
    let n = d.len();
    let unclosed = || err_at(d, start, &crate::tr!("незакритий рядок", "незакрытая строка", "unclosed string"));
    loop {
        let k = memchr::memchr2(q, b'\\', &d[i..]).ok_or_else(unclosed)?;
        out.extend_from_slice(&d[i..i + k]);
        i += k;
        if d[i] == q {
            return Ok((String::from_utf8_lossy(&out).into_owned(), i + 1));
        }
        // экранирование
        let c = *d.get(i + 1).ok_or_else(unclosed)?;
        i += 2;
        match c {
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'r' => out.push(b'\r'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'v' => out.push(11),
            b'0' => out.push(0),
            b'\n' => {}
            b'\r' => {
                if d.get(i) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'x' => {
                let h = std::str::from_utf8(&d[i..(i + 2).min(n)]).ok().and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(unclosed)?;
                let mut b = [0u8; 4];
                out.extend_from_slice(char::from_u32(h).unwrap_or('\u{fffd}').encode_utf8(&mut b).as_bytes());
                i += 2;
            }
            b'u' => {
                let hex = |p: usize| std::str::from_utf8(&d[p..(p + 4).min(n)]).ok().and_then(|h| u32::from_str_radix(h, 16).ok());
                let mut cp = hex(i).ok_or_else(unclosed)?;
                i += 4;
                if (0xD800..0xDC00).contains(&cp) && d[i..].starts_with(b"\\u") {
                    if let Some(lo) = hex(i + 2).filter(|lo| (0xDC00..0xE000).contains(lo)) {
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                        i += 6;
                    }
                }
                let mut b = [0u8; 4];
                out.extend_from_slice(char::from_u32(cp).unwrap_or('\u{fffd}').encode_utf8(&mut b).as_bytes());
            }
            other => out.push(other), // \" \' \\ \/ и любой другой символ — сам символ
        }
    }
}

/// Число JSON5 в запись JSON.
fn json5_number(t: &str) -> Option<String> {
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let sign = if neg { "-" } else { "" };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        let v = u128::from_str_radix(hex, 16).ok()?;
        return Some(format!("{sign}{v}"));
    }
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    let mut s = body.to_string();
    if s.starts_with('.') {
        s.insert(0, '0');
    }
    if let Some(p) = s.find('.') {
        // "5." и "5.e3" → "5.0", "5.0e3"
        if s[p + 1..].is_empty() || s.as_bytes()[p + 1].eq_ignore_ascii_case(&b'e') {
            s.insert(p + 1, '0');
        }
    }
    // ведущие нули ("007") JSON не разрешает
    let int_end = s.find(['.', 'e', 'E']).unwrap_or(s.len());
    let int = s[..int_end].trim_start_matches('0');
    let int = if int.is_empty() { "0" } else { int };
    let s = format!("{int}{}", &s[int_end..]);
    serde_json::from_str::<serde_json::Value>(&s).ok()?;
    Some(format!("{sign}{s}"))
}

// ---------- CSV → JSON ----------

/// Разделитель по первой строке (вне кавычек): `,` `;` `\t` или `|`.
/// Строка Excel «sep=;» в начале задаёт его явно.
fn csv_separator(d: &[u8]) -> (u8, usize) {
    if d.len() >= 5 && d[..4].eq_ignore_ascii_case(b"sep=") {
        let skip = memchr::memchr(b'\n', d).map_or(d.len(), |k| k + 1);
        return (d[4], skip);
    }
    let mut counts = [0usize; 4];
    let seps = [b',', b';', b'\t', b'|'];
    let mut q = false;
    for &b in d.iter().take(64 << 10) {
        match b {
            b'"' => q = !q,
            b'\n' if !q => break,
            _ if !q => {
                if let Some(k) = seps.iter().position(|&s| s == b) {
                    counts[k] += 1;
                }
            }
            _ => {}
        }
    }
    let best = (0..4).max_by_key(|&k| (counts[k], usize::from(k == 0))).unwrap();
    (seps[best], 0)
}

/// Читает одну запись CSV с позиции `i`: (поля, позиция следующей записи).
fn csv_record(d: &[u8], mut i: usize, sep: u8, fields: &mut Vec<String>) -> usize {
    fields.clear();
    let n = d.len();
    let mut cur: Vec<u8> = Vec::new();
    loop {
        if i < n && d[i] == b'"' {
            // поле в кавычках: "" внутри — одна кавычка
            i += 1;
            loop {
                match memchr::memchr(b'"', &d[i..]) {
                    None => {
                        cur.extend_from_slice(&d[i..]);
                        i = n;
                        break;
                    }
                    Some(k) => {
                        cur.extend_from_slice(&d[i..i + k]);
                        i += k + 1;
                        if i < n && d[i] == b'"' {
                            cur.push(b'"');
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            // мусор между закрывающей кавычкой и разделителем — добавляем как есть
            while i < n && d[i] != sep && d[i] != b'\n' && d[i] != b'\r' {
                cur.push(d[i]);
                i += 1;
            }
        } else {
            while i < n && d[i] != sep && d[i] != b'\n' && d[i] != b'\r' {
                cur.push(d[i]);
                i += 1;
            }
        }
        fields.push(String::from_utf8_lossy(&cur).into_owned());
        cur.clear();
        if i < n && d[i] == sep {
            i += 1;
            continue;
        }
        // конец строки
        if i < n && d[i] == b'\r' {
            i += 1;
        }
        if i < n && d[i] == b'\n' {
            i += 1;
        }
        return i;
    }
}

/// Число в записи JSON без потерь (без ведущих нулей, не слишком длинное) — числом.
fn csv_number(s: &str) -> bool {
    let t = s.strip_prefix('-').unwrap_or(s);
    if t.is_empty() || t.len() > 17 || !t.as_bytes()[0].is_ascii_digit() {
        return false;
    }
    if t.len() > 1 && t.starts_with('0') && t.as_bytes()[1] != b'.' {
        return false; // «007», индексы, телефоны — строкой
    }
    serde_json::from_str::<serde_json::Number>(s).is_ok() && !s.ends_with('.')
}

/// CSV / TSV в массив объектов JSON (по объекту на строку). Ключи — первая строка
/// (пустые — «column N», повторы — «имя_2»), числа — числами, остальное — строками.
pub fn csv_to_json(d: &[u8], out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut w = std::io::BufWriter::with_capacity(1 << 20, out);
    let (sep, mut i) = csv_separator(d);
    let total = d.len() as u64;
    let mut fields = Vec::new();
    i = csv_record(d, i, sep, &mut fields);
    let mut headers: Vec<String> = Vec::new();
    for (k, h) in fields.iter().enumerate() {
        let mut name = h.trim().to_string();
        if name.is_empty() {
            name = format!("column {}", k + 1);
        }
        let base = name.clone();
        let mut n = 2;
        while headers.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        headers.push(name);
    }
    let keys: Vec<String> = headers.iter().map(|h| serde_json::to_string(h).unwrap()).collect();
    w.write_all(b"[").map_err(io)?;
    let mut first = true;
    let mut next_report = 4 << 20;
    while i < d.len() {
        if i >= next_report {
            next_report = i + (4 << 20);
            if !progress(i as u64, total) {
                return Ok(false);
            }
        }
        i = csv_record(d, i, sep, &mut fields);
        if fields.len() == 1 && fields[0].is_empty() {
            continue; // пустая строка
        }
        w.write_all(if first { b"\n  {" } else { b",\n  {" }).map_err(io)?;
        first = false;
        for (k, f) in fields.iter().enumerate() {
            if k > 0 {
                w.write_all(b", ").map_err(io)?;
            }
            let extra;
            let key = match keys.get(k) {
                Some(key) => key.as_str(),
                None => {
                    extra = serde_json::to_string(&format!("column {}", k + 1)).unwrap();
                    &extra
                }
            };
            w.write_all(key.as_bytes()).map_err(io)?;
            w.write_all(b": ").map_err(io)?;
            if csv_number(f) {
                w.write_all(f.as_bytes()).map_err(io)?;
            } else {
                w.write_all(serde_json::to_string(f).unwrap().as_bytes()).map_err(io)?;
            }
        }
        w.write_all(b"}").map_err(io)?;
    }
    w.write_all(if first { b"]\n" } else { b"\n]\n" }).map_err(io)?;
    w.flush().map_err(io)?;
    progress(total, total);
    Ok(true)
}
