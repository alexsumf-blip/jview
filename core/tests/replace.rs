use jview_core::replace::{self, ReplaceOptions};
use jview_core::{Document, OpenOptions, Scope, SearchOptions};

fn run(bytes: &[u8], ext: &str, pattern: &str, rep: &str, regex: bool, case: bool, word: bool, scope: Scope) -> (String, u64) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(format!("doc.{ext}"));
    std::fs::write(&p, bytes).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    let o = ReplaceOptions {
        find: SearchOptions { pattern: pattern.into(), regex, case_sensitive: case, whole_word: word, scope, ..Default::default() },
        replacement: rep.into(),
    };
    let mut out = Vec::new();
    let n = replace::replace_all(&doc.view(), doc.head(), &o, &mut out, &mut |_, _| true).unwrap().unwrap();
    (String::from_utf8(out).unwrap(), n)
}

#[test]
fn json_values_and_keys() {
    let src = br#"{"name": "Kyiv", "other": {"name": "kyiv city"}, "n": 5}"#;
    let (out, n) = run(src, "json", "kyiv", "Lviv", false, false, false, Scope::All);
    assert_eq!(n, 2);
    assert_eq!(out, r#"{"name": "Lviv", "other": {"name": "Lviv city"}, "n": 5}"#);
    let (out, n) = run(src, "json", "name", "title", false, true, false, Scope::Keys);
    assert_eq!(n, 2);
    assert_eq!(out, r#"{"title": "Kyiv", "other": {"title": "kyiv city"}, "n": 5}"#);
    let (out, n) = run(src, "json", "name", "title", false, true, false, Scope::Values);
    assert_eq!(n, 0);
    assert_eq!(out.as_bytes(), src);
}

#[test]
fn json_regex_groups_escapes_and_cyrillic() {
    let src = "[\"2024-01-05\", \"\\u041f\\u0440\\u0438\\u0432\\u0435\\u0442\", \"a\\\"b\"]".as_bytes();
    let (out, n) = run(src, "json", r"(\d+)-(\d+)-(\d+)", "$3.$2.$1", true, false, false, Scope::All);
    assert_eq!(n, 1);
    assert!(out.starts_with("[\"05.01.2024\", \"\\u041f"), "{out}");
    let (out, n) = run(src, "json", "ПРИВЕТ", "Hi \"you\"", false, false, false, Scope::All);
    assert_eq!(n, 1);
    assert_eq!(out, r#"["2024-01-05", "Hi \"you\"", "a\"b"]"#);
    // целое слово
    let (_, n) = run(br#"["cat", "concat", "cat food"]"#, "json", "cat", "dog", false, false, true, Scope::All);
    assert_eq!(n, 2);
    // в обычном режиме $1 не подставляется
    let (out, _) = run(br#"["a"]"#, "json", "a", "$1", false, false, false, Scope::All);
    assert_eq!(out, r#"["$1"]"#);
}

#[test]
fn xml_text_and_attributes() {
    let src = br#"<?xml version="1.0"?><!-- old --><a id="old"><b>old &amp; new</b><![CDATA[old]]><c x='1'>x</c></a>"#;
    let (out, n) = run(src, "xml", "old", "<new>", false, false, false, Scope::All);
    assert_eq!(n, 3);
    assert_eq!(out, r#"<?xml version="1.0"?><!-- old --><a id="&lt;new>"><b>&lt;new&gt; &amp; new</b><![CDATA[<new>]]><c x='1'>x</c></a>"#);
    let (out, n) = run(src, "xml", "old", "z", false, false, false, Scope::Keys);
    assert_eq!(n, 0);
    assert_eq!(out.as_bytes(), src);
}

#[test]
fn query_scope_rejected() {
    let o = ReplaceOptions { find: SearchOptions { pattern: "$.a".into(), scope: Scope::Query, ..Default::default() }, replacement: String::new() };
    assert!(replace::check(&o).is_err());
}
