use jview_core::diff::{self, DiffKind, DiffOptions};
use jview_core::{Document, OpenOptions};

fn doc(dir: &std::path::Path, name: &str, text: &str) -> Document {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap()
}

fn run(a: &str, b: &str, ext: &str) -> Vec<(DiffKind, String, String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let da = doc(dir.path(), &format!("a.{ext}"), a);
    let db = doc(dir.path(), &format!("b.{ext}"), b);
    let r = diff::diff(&da.view(), &db.view(), &DiffOptions::default(), &mut |_, _| true).unwrap();
    r.diffs.into_iter().map(|d| (d.kind, d.path, d.left_text, d.right_text)).collect()
}

#[test]
fn json_objects_and_arrays() {
    let a = r#"{"name":"a","n":1,"tags":[1,2,3],"o":{"x":true,"y":null},"gone":1}"#;
    let b = r#"{
        "o": {"y": null, "x": false},
        "n": 1.0,
        "name": "a",
        "tags": [1, 5],
        "new": "z"
    }"#;
    let d = run(a, b, "json");
    let paths: Vec<_> = d.iter().map(|x| (x.0, x.1.as_str())).collect();
    assert_eq!(
        paths,
        vec![
            (DiffKind::Changed, "$.tags[1]"),
            (DiffKind::Removed, "$.tags[2]"),
            (DiffKind::Changed, "$.o.x"),
            (DiffKind::Removed, "$.gone"),
            (DiffKind::Added, "$.new"),
        ],
        "{d:?}"
    );
    assert_eq!(d[2].2, "true");
    assert_eq!(d[2].3, "false");
}

#[test]
fn same_and_type_change() {
    assert!(run(r#"[1,{"a":"b"}]"#, "[1, {\"a\": \"b\"}]\n", "json").is_empty());
    let d = run(r#"{"a":[1]}"#, r#"{"a":{"0":1}}"#, "json");
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].0, DiffKind::Changed);
    assert_eq!(d[0].1, "$.a");
    let d = run(r#"{"key with space":1}"#, r#"{"key with space":2}"#, "json");
    assert_eq!(d[0].1, r#"$["key with space"]"#);
}

#[test]
fn ndjson_lines() {
    let d = run("{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n", "{\"a\":1}\n{\"a\":20}\n", "ndjson");
    let paths: Vec<_> = d.iter().map(|x| (x.0, x.1.as_str())).collect();
    assert_eq!(paths, vec![(DiffKind::Changed, "$[1].a"), (DiffKind::Removed, "$[2]")]);
}

#[test]
fn xml_elements_attributes_text() {
    let a = r#"<?xml version="1.0"?>
<catalog>
  <book id="1"><title>A</title></book>
  <book id="2"><title>B</title><year>2000</year></book>
  <!-- comment -->
</catalog>"#;
    let b = r#"<catalog><book id="1"><title>A</title></book><book id="3" lang="en"><title>B2</title></book><book id="4"/></catalog>"#;
    let d = run(a, b, "xml");
    let paths: Vec<_> = d.iter().map(|x| (x.0, x.1.as_str())).collect();
    assert_eq!(
        paths,
        vec![
            (DiffKind::Changed, "/catalog/book[2]/@id"),
            (DiffKind::Changed, "/catalog/book[2]/title[1]/text()[1]"),
            (DiffKind::Removed, "/catalog/book[2]/year[1]"),
            (DiffKind::Added, "/catalog/book[2]/@lang"),
            (DiffKind::Added, "/catalog/book[3]"),
        ],
        "{d:?}"
    );
}

#[test]
fn limit_and_cancel() {
    let a: String = format!("[{}]", (0..5000).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
    let b: String = format!("[{}]", (0..5000).map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(","));
    let dir = tempfile::tempdir().unwrap();
    let da = doc(dir.path(), "a.json", &a);
    let db = doc(dir.path(), "b.json", &b);
    let r = diff::diff(&da.view(), &db.view(), &DiffOptions { max: 100 }, &mut |_, _| true).unwrap();
    assert_eq!(r.diffs.len(), 100);
    assert!(r.truncated);
    assert!(diff::summary(&r).contains("100+"));
    assert!(diff::diff(&da.view(), &db.view(), &DiffOptions::default(), &mut |_, _| false).is_err());
}

#[test]
fn reordered_keys_in_big_object() {
    // 3000 ключей, во втором файле в обратном порядке и один изменён
    let keys: Vec<String> = (0..3000).map(|i| format!("\"k{i}\":{i}")).collect();
    let a = format!("{{{}}}", keys.join(","));
    let mut rev: Vec<String> = (0..3000).rev().map(|i| format!("\"k{i}\":{}", if i == 1234 { 0 } else { i })).collect();
    rev.push("\"extra\":1".into());
    let b = format!("{{{}}}", rev.join(","));
    let d = run(&a, &b, "json");
    let paths: Vec<_> = d.iter().map(|x| (x.0, x.1.as_str())).collect();
    assert_eq!(paths, vec![(DiffKind::Changed, "$.k1234"), (DiffKind::Added, "$.extra")]);
}
