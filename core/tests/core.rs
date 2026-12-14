use jview_core::*;
use serde_json::{Map, Value};
use std::io::Write;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn rand_string(r: &mut Rng) -> String {
    const PARTS: &[&str] = &["abc", "Привет", "мир", " ", "\"", "\\", "/", "\n", "\t", "😀", "ё", "Ї", "x", "{", "]", ",", ":", "\u{1}"];
    let n = r.below(6);
    (0..n).map(|_| PARTS[r.below(PARTS.len() as u64) as usize]).collect()
}

fn rand_value(r: &mut Rng, depth: u32) -> Value {
    let k = if depth > 5 { r.below(4) } else { r.below(7) };
    match k {
        0 => Value::String(rand_string(r)),
        1 => Value::from((r.next() as i64) >> r.below(60)),
        2 => Value::from((r.below(1_000_000) as f64) / 7.0),
        3 => [Value::Null, Value::Bool(true), Value::Bool(false)][r.below(3) as usize].clone(),
        4 | 5 => {
            // иногда большие массивы, чтобы задеть индекс и контрольные точки
            let big = depth < 2 && r.below(4) == 0;
            let n = if big { 300 + r.below(2000) } else { r.below(6) };
            let d = if big { depth + 4 } else { depth + 1 };
            Value::Array((0..n).map(|_| rand_value(r, d)).collect())
        }
        _ => {
            let big = depth < 2 && r.below(4) == 0;
            let n = if big { 200 + r.below(800) } else { r.below(6) };
            let d = if big { depth + 4 } else { depth + 1 };
            let mut m = Map::new();
            for i in 0..n {
                m.insert(format!("{}{}", rand_string(r), i), rand_value(r, d));
            }
            Value::Object(m)
        }
    }
}

fn rebuild(v: &View, ch: &Child) -> Value {
    match ch.kind {
        ValueKind::Object | ValueKind::Array => {
            let c = v.container(ch.value.start);
            let kids = v.children(&c, 0, usize::MAX);
            assert_eq!(kids.len() as u64, c.child_count);
            if ch.kind == ValueKind::Object {
                let mut m = Map::new();
                for k in &kids {
                    m.insert(v.key_text(k).unwrap(), rebuild(v, k));
                }
                Value::Object(m)
            } else {
                Value::Array(kids.iter().map(|k| rebuild(v, k)).collect())
            }
        }
        ValueKind::String => Value::String(v.string_value(ch.value, usize::MAX).0),
        _ => serde_json::from_slice(v.raw(ch.value)).unwrap(),
    }
}

fn first_diff(a: &Value, b: &Value, path: String) -> String {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            if x.len() != y.len() {
                let missing: Vec<_> = y.keys().filter(|k| !x.contains_key(*k)).take(3).collect();
                let extra: Vec<_> = x.keys().filter(|k| !y.contains_key(*k)).take(3).collect();
                return format!("{path}: len {} vs {}, missing {:?} extra {:?}", x.len(), y.len(), missing, extra);
            }
            for (k, v) in y {
                match x.get(k) {
                    None => return format!("{path}: no key {k:?}"),
                    Some(w) if w != v => return first_diff(w, v, format!("{path}.{k:?}")),
                    _ => {}
                }
            }
            "?".into()
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return format!("{path}: len {} vs {}", x.len(), y.len());
            }
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                if p != q {
                    return first_diff(p, q, format!("{path}[{i}]"));
                }
            }
            "?".into()
        }
        _ => format!("{path}: got {a:?} want {b:?}"),
    }
}

fn index_bytes(data: &[u8]) -> Index {
    index::build(data, &mut |_, _| true).unwrap()
}

/// Проверка: случайный доступ к детям и locate совпадают с полным обходом.
fn check_random_access(v: &View, ch: &Child, r: &mut Rng) {
    if !matches!(ch.kind, ValueKind::Object | ValueKind::Array) {
        return;
    }
    let c = v.container(ch.value.start);
    let all = v.children(&c, 0, usize::MAX);
    for _ in 0..3 {
        if all.is_empty() {
            break;
        }
        let from = r.below(all.len() as u64);
        let part = v.children(&c, from, 5);
        for (i, p) in part.iter().enumerate() {
            assert_eq!(p.value, all[from as usize + i].value);
        }
        let t = &all[from as usize];
        if t.kind == ValueKind::String && t.value.len() > 2 {
            let loc = v.locate(t.value.start + 1);
            assert_eq!(loc.place, HitPlace::Value);
            assert_eq!(loc.path.last().unwrap().value, t.value);
        }
        if let Some(k) = t.key {
            let loc = v.locate(k.start);
            assert_eq!(loc.place, HitPlace::Key);
        }
    }
    for k in all.iter().take(4) {
        check_random_access(v, k, r);
    }
}

#[test]
fn roundtrip_random() {
    let mut r = Rng(0x9E3779B97F4A7C15);
    let mut big_seen = 0;
    for round in 0..60 {
        let val = rand_value(&mut r, 0);
        let text = if round % 2 == 0 { serde_json::to_vec(&val).unwrap() } else { serde_json::to_vec_pretty(&val).unwrap() };
        let idx = index_bytes(&text);
        assert!(idx.error.is_none(), "{:?}", idx.error);
        big_seen += idx.containers.len();
        let v = View { data: &text, idx: &idx };
        let root = v.root();
        assert_eq!(root.child_count, 1);
        let top = v.children(&root, 0, 1).pop().unwrap();
        let got = rebuild(&v, &top);
        if got != val {
            panic!("round {round}: {}", first_diff(&got, &val, "$".into()));
        }
        check_random_access(&v, &top, &mut r);
    }
    assert!(big_seen > 10, "большие контейнеры почти не встретились: {big_seen}");
}

#[test]
fn ndjson() {
    let text = b"{\"a\":1}\n{\"a\":2}\n[3]\n\"x\"\n";
    let idx = index_bytes(text);
    assert!(idx.error.is_none());
    let v = View { data: text, idx: &idx };
    let kids = v.children(&v.root(), 0, 100);
    assert_eq!(kids.len(), 4);
    let loc = v.locate(text.iter().position(|&b| b == b'2').unwrap() as u64);
    assert_eq!(v.path_string(&loc.path), "$[1].a");
}

#[test]
fn broken_file_shows_prefix() {
    let text = br#"{"a": [1, 2, 3], "b": {"c": "d"}, "e": [1, 2, @ ]}"#;
    let idx = index_bytes(text);
    let e = idx.error.as_ref().unwrap();
    assert_eq!(text[e.offset as usize], b'@');
    let v = View { data: text, idx: &idx };
    let top = v.children(&v.root(), 0, 1).pop().unwrap();
    let c = v.container(top.value.start);
    let kids = v.children(&c, 0, 100);
    assert_eq!(kids.len(), 3);
    assert_eq!(v.key_text(&kids[1]).unwrap(), "b");

    let truncated = br#"[{"a":1},{"b":[1,2"#;
    let idx = index_bytes(truncated);
    assert!(idx.error.is_some());
    let v = View { data: truncated, idx: &idx };
    let top = v.children(&v.root(), 0, 1).pop().unwrap();
    assert_eq!(v.container(top.value.start).child_count, 2);
}

fn open_bytes(bytes: &[u8], enc: Option<&str>) -> Document {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(bytes).unwrap();
    let opts = OpenOptions { encoding: enc.map(|s| s.to_string()), temp_dir: None, ..Default::default() };
    Document::open(f.path(), &opts, &mut |_, _, _| true).unwrap()
}

fn first_string(doc: &Document) -> String {
    let v = doc.view();
    let top = v.children(&v.root(), 0, 1).pop().unwrap();
    let c = v.container(top.value.start);
    let k = v.children(&c, 0, 1).pop().unwrap();
    v.string_value(k.value, 1000).0
}

#[test]
fn encodings() {
    let s = "{\"имя\": \"Тарас Шевченко, ґанок, ёж\"}";
    let want = "Тарас Шевченко, ґанок, ёж";

    let d = open_bytes(s.as_bytes(), None);
    assert_eq!(d.encoding.encoding.name(), "UTF-8");
    assert_eq!(first_string(&d), want);

    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(s.as_bytes());
    assert_eq!(first_string(&open_bytes(&b, None)), want);

    let mut u16le = vec![0xFF, 0xFE];
    for u in s.encode_utf16() {
        u16le.extend_from_slice(&u.to_le_bytes());
    }
    let d = open_bytes(&u16le, None);
    assert_eq!(d.encoding.encoding.name(), "UTF-16LE");
    assert_eq!(first_string(&d), want);

    let u16be_nobom: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
    assert_eq!(first_string(&open_bytes(&u16be_nobom, None)), want);

    let u32le: Vec<u8> = s.chars().flat_map(|c| (c as u32).to_le_bytes()).collect();
    let d = open_bytes(&u32le, None);
    assert_eq!(d.encoding.encoding.name(), "UTF-32LE");
    assert_eq!(first_string(&d), want);

    // windows-1251 без каких-либо подсказок — угадываем
    let long = "{\"текст\": \"Это обычный русский текст в старой кодировке, его надо распознать автоматически без подсказок.\"}";
    let (cp, _, _) = encoding_rs::WINDOWS_1251.encode(long);
    let d = open_bytes(&cp, None);
    assert_eq!(d.encoding.encoding.name(), "windows-1251");
    assert!(first_string(&d).starts_with("Это обычный"));

    // KOI8-R вручную
    let ru = "{\"имя\": \"Ёлка и ёжик\"}";
    let (k, _, _) = encoding_rs::KOI8_R.encode(ru);
    assert_eq!(first_string(&open_bytes(&k, Some("koi8-r"))), "Ёлка и ёжик");
}

#[test]
fn search_finds_escaped_and_cyrillic_case() {
    let esc: String = "Привет".encode_utf16().map(|u| format!("\\u{:04x}", u)).collect();
    let text_s = format!(r#"{{"name": "{esc} world", "msg": "ПРИВЕТ", "privet": 1, "list": ["привет"]}}"#);
    let text = text_s.as_bytes();
    let idx = index_bytes(text);
    let v = View { data: text, idx: &idx };
    let run = |o: SearchOptions| {
        let mut hits = vec![];
        search::search(&v, &o, 0, &mut |_, _| true, &mut |h| hits.push(h)).unwrap();
        hits
    };
    let o = SearchOptions { pattern: "привет".into(), ..Default::default() };
    assert_eq!(run(o.clone()).len(), 3);
    assert_eq!(run(SearchOptions { case_sensitive: true, ..o.clone() }).len(), 1);
    let o = SearchOptions { pattern: "name".into(), scope: Scope::Keys, ..Default::default() };
    assert_eq!(run(o).len(), 1);
    let o = SearchOptions { pattern: "priv".into(), scope: Scope::Values, ..Default::default() };
    assert_eq!(run(o).len(), 0);
    let o = SearchOptions { pattern: "wor".into(), whole_word: true, ..Default::default() };
    assert_eq!(run(o).len(), 0);
    let o = SearchOptions { pattern: r"\bw\w+".into(), regex: true, ..Default::default() };
    let h = run(o);
    assert_eq!(h.len(), 1);
    let loc = v.locate(h[0].offset);
    assert_eq!(v.path_string(&loc.path), "$.name");
    let loc = v.locate(text.windows(6).position(|w| w == b"\"\xd0\xbf\xd1\x80\xd0").unwrap() as u64 + 1);
    assert_eq!(v.path_string(&loc.path), "$.list[0]");
}
