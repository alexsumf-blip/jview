use jview_core::edit::{self, Patch};
use jview_core::outline::Node;
use jview_core::{Document, OpenOptions};

fn open_bytes(bytes: &[u8], ext: &str) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(format!("doc.{ext}"));
    std::fs::write(&p, bytes).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    (dir, doc)
}

/// Узел по номерам детей: [0] — корень, [0, 2] — третий ребёнок корня…
fn node(doc: &Document, path: &[u64]) -> Node {
    let v = doc.view();
    let mut c = v.root();
    let mut child = None;
    for (i, &n) in path.iter().enumerate() {
        let ch = v.children(&c, n, 1).remove(0);
        if i + 1 < path.len() {
            c = v.container(ch.value.start);
        }
        child = Some(ch);
    }
    Node::Value { child: child.unwrap(), in_array: false }
}

/// Применить правку и вернуть новый текст файла (и проверить, что отмена возвращает исходный).
fn apply(doc: &Document, p: &Patch) -> Vec<u8> {
    let mut out = Vec::new();
    let inv = edit::write(doc, p, &mut out, &mut |_, _| true).unwrap().unwrap();
    // отмена: применяем обратную правку к результату
    let (_d2, doc2) = open_bytes(&out, "tmp");
    let mut back = Vec::new();
    edit::write(&doc2, &inv, &mut back, &mut |_, _| true).unwrap().unwrap();
    let mut orig = doc.head().to_vec();
    orig.extend_from_slice(doc.data());
    assert_eq!(String::from_utf8_lossy(&back), String::from_utf8_lossy(&orig), "undo must restore the file");
    out
}

fn s(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap()
}

const J: &str = r#"{"name": "Ann", "age": 30, "tags": ["a", "b", "c"], "one": [1], "obj": {"x": 1}}"#;

#[test]
fn json_set_values() {
    let (_d, doc) = open_bytes(J.as_bytes(), "json");
    let v = doc.view();
    let name = node(&doc, &[0, 0]);
    let e = edit::begin(&v, &name).unwrap();
    assert_eq!(e.text, "Ann");
    assert!(!e.raw);
    assert_eq!(e.name.as_deref(), Some("name"));
    let out = s(apply(&doc, &edit::set_value(&v, &name, "Say \"hi\"\nnow", false).unwrap()));
    let val: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(val["name"], "Say \"hi\"\nnow");

    let age = node(&doc, &[0, 1]);
    assert!(edit::begin(&v, &age).unwrap().raw);
    let out = s(apply(&doc, &edit::set_value(&v, &age, " 31.5 ", true).unwrap()));
    assert!(out.contains("\"age\": 31.5,"), "{out}");
    assert!(edit::set_value(&v, &age, "31,5", true).is_err());

    // строку можно заменить JSON-значением другого типа
    let out = s(apply(&doc, &edit::set_value(&v, &name, "null", true).unwrap()));
    assert!(out.starts_with(r#"{"name": null,"#), "{out}");

    let obj = node(&doc, &[0, 4]);
    let e = edit::begin(&v, &obj).unwrap();
    assert!(e.raw && e.text.contains("\"x\": 1"), "{}", e.text);
    let out = s(apply(&doc, &edit::set_value(&v, &obj, "{\n  \"y\": [true]\n}", true).unwrap()));
    let val: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(val["obj"]["y"][0], true);
}

#[test]
fn json_rename_and_delete() {
    let (_d, doc) = open_bytes(J.as_bytes(), "json");
    let v = doc.view();
    let out = s(apply(&doc, &edit::rename(&v, &node(&doc, &[0, 1]), "возраст \"лет\"").unwrap()));
    let val: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(val["возраст \"лет\""], 30);
    assert!(edit::rename(&v, &node(&doc, &[0, 2, 1]), "x").is_err(), "array items have no key");

    let check = |p: Patch, expect: serde_json::Value| {
        let out = s(apply(&doc, &p));
        let val: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
        assert_eq!(val, expect, "{out}");
    };
    let base: serde_json::Value = serde_json::from_str(J).unwrap();
    // первый, средний, последний элемент массива; единственный элемент; первый и последний ключ
    let mut e = base.clone();
    e["tags"] = serde_json::json!(["b", "c"]);
    check(edit::delete(&v, &node(&doc, &[0, 2, 0])).unwrap(), e);
    let mut e = base.clone();
    e["tags"] = serde_json::json!(["a", "c"]);
    check(edit::delete(&v, &node(&doc, &[0, 2, 1])).unwrap(), e);
    let mut e = base.clone();
    e["tags"] = serde_json::json!(["a", "b"]);
    check(edit::delete(&v, &node(&doc, &[0, 2, 2])).unwrap(), e);
    let mut e = base.clone();
    e["one"] = serde_json::json!([]);
    check(edit::delete(&v, &node(&doc, &[0, 3, 0])).unwrap(), e);
    let mut e = base.clone();
    e.as_object_mut().unwrap().remove("name");
    check(edit::delete(&v, &node(&doc, &[0, 0])).unwrap(), e);
    let mut e = base.clone();
    e.as_object_mut().unwrap().remove("obj");
    check(edit::delete(&v, &node(&doc, &[0, 4])).unwrap(), e);

    assert!(edit::delete(&v, &node(&doc, &[0])).is_err(), "root");
}

#[test]
fn ndjson_lines() {
    let nd = "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n";
    let (_d, doc) = open_bytes(nd.as_bytes(), "ndjson");
    let v = doc.view();
    assert_eq!(s(apply(&doc, &edit::delete(&v, &node(&doc, &[1])).unwrap())), "{\"a\":1}\n{\"a\":3}\n");
    // многострочный ввод превращается в одну строку
    let out = s(apply(&doc, &edit::set_value(&v, &node(&doc, &[2]), "{\n  \"b\": [1, 2]\n}", true).unwrap()));
    assert_eq!(out, "{\"a\":1}\n{\"a\":2}\n{\"b\":[1,2]}\n");
    assert!(!edit::begin(&v, &node(&doc, &[0])).unwrap().text.contains('\n'));
}

#[test]
fn bom_is_kept() {
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(br#"{"a": 1}"#);
    let (_d, doc) = open_bytes(&b, "json");
    let v = doc.view();
    let out = apply(&doc, &edit::set_value(&v, &node(&doc, &[0, 0]), "2", true).unwrap());
    assert_eq!(out, [&[0xEF, 0xBB, 0xBF][..], br#"{"a": 2}"#].concat());
}

const X: &str = "<root>\n  <item id=\"1\" kind='a'>Tom &amp; Jerry</item>\n  <item id=\"2\"/>\n  <note><![CDATA[x < y]]></note>\n</root>";

#[test]
fn xml_edits() {
    let (_d, doc) = open_bytes(X.as_bytes(), "xml");
    let v = doc.view();
    // атрибуты идут первыми среди детей элемента
    let id = node(&doc, &[0, 0, 0]);
    let e = edit::begin(&v, &id).unwrap();
    assert_eq!((e.text.as_str(), e.name.as_deref()), ("1", Some("id")));
    let out = s(apply(&doc, &edit::set_value(&v, &id, "a\"b<c", false).unwrap()));
    assert!(out.contains("<item id=\"a&quot;b&lt;c\" kind='a'>"), "{out}");
    let kind = node(&doc, &[0, 0, 1]);
    let out = s(apply(&doc, &edit::set_value(&v, &kind, "it's", false).unwrap()));
    assert!(out.contains("kind='it&apos;s'"), "{out}");
    let out = s(apply(&doc, &edit::rename(&v, &kind, "type").unwrap()));
    assert!(out.contains(" type='a'"), "{out}");
    let out = s(apply(&doc, &edit::delete(&v, &kind).unwrap()));
    assert!(out.contains("<item id=\"1\">Tom"), "{out}");

    let text = node(&doc, &[0, 0, 2]);
    assert_eq!(edit::begin(&v, &text).unwrap().text, "Tom & Jerry");
    let out = s(apply(&doc, &edit::set_value(&v, &text, "a < b & c", false).unwrap()));
    assert!(out.contains(">a &lt; b &amp; c</item>"), "{out}");

    // переименование элемента меняет оба тега; самозакрывающийся — один
    let item = node(&doc, &[0, 0]);
    let out = s(apply(&doc, &edit::rename(&v, &item, "entry").unwrap()));
    assert!(out.contains("<entry id=\"1\" kind='a'>Tom &amp; Jerry</entry>"), "{out}");
    let item2 = node(&doc, &[0, 1]);
    let out = s(apply(&doc, &edit::rename(&v, &item2, "x").unwrap()));
    assert!(out.contains("<x id=\"2\"/>"), "{out}");
    assert!(edit::rename(&v, &item, "1bad").is_err());

    // удаление элемента вместе с отступом
    let out = s(apply(&doc, &edit::delete(&v, &item2).unwrap()));
    assert_eq!(out, X.replace("\n  <item id=\"2\"/>", ""));

    // элемент целиком как разметка
    let out = s(apply(&doc, &edit::set_value(&v, &item2, "<item id=\"3\"><b/></item>", true).unwrap()));
    assert!(out.contains("<item id=\"3\"><b/></item>"), "{out}");
    assert!(edit::set_value(&v, &item2, "<item>", true).is_err());

    let cdata = node(&doc, &[0, 2, 0]);
    assert_eq!(edit::begin(&v, &cdata).unwrap().text, "x < y");
    let out = s(apply(&doc, &edit::set_value(&v, &cdata, "p && q", false).unwrap()));
    assert!(out.contains("<![CDATA[p && q]]>"), "{out}");
    assert!(edit::set_value(&v, &cdata, "]]>", false).is_err());

    assert!(edit::delete(&v, &node(&doc, &[0])).is_err(), "root");
}

#[test]
fn not_editable_documents() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(J.as_bytes()).unwrap();
    let (_d, doc) = open_bytes(&gz.finish().unwrap(), "json.gz");
    assert!(edit::check_document(&doc).is_err());
    // UTF-16
    let mut u16 = vec![0xFF, 0xFE];
    for c in J.encode_utf16() {
        u16.extend_from_slice(&c.to_le_bytes());
    }
    let (_d, doc) = open_bytes(&u16, "json");
    assert!(edit::check_document(&doc).is_err());
    let (_d, doc) = open_bytes(J.as_bytes(), "json");
    assert!(edit::check_document(&doc).is_ok());
}

#[test]
fn temp_and_commit() {
    let (d, doc) = open_bytes(J.as_bytes(), "json");
    let v = doc.view();
    let p = edit::set_value(&v, &node(&doc, &[0, 1]), "99", true).unwrap();
    let (tmp, inv) = edit::write_temp(&doc, &p, &mut |_, _| true).unwrap().unwrap();
    assert!(tmp.starts_with(d.path()));
    let path = doc.path.clone();
    drop(doc);
    edit::commit(&tmp, &path).unwrap();
    assert!(!tmp.exists());
    assert!(std::fs::read_to_string(&path).unwrap().contains("\"age\": 99"));
    assert_eq!(Patch::from_bytes(&inv.to_bytes()).unwrap(), inv);
}
