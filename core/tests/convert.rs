use jview_core::convert::Source;
use jview_core::export::{self, ExportMode};
use jview_core::transform::Target;
use jview_core::{Document, OpenOptions};

fn open(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    (dir, doc)
}

fn conv(doc: &Document, t: Target) -> String {
    let mut out = Vec::new();
    assert!(export::export_document(&doc.view(), ExportMode::Convert(t), &mut out, &mut |_, _| true).unwrap());
    String::from_utf8(out).unwrap()
}

fn yaml_to_json(y: &str) -> serde_json::Value {
    let (_d, doc) = open("x.yaml", y.as_bytes());
    serde_json::from_slice(doc.data()).unwrap()
}

#[test]
fn json_to_yaml_roundtrip() {
    let src = r#"{"name": "JView", "n": 1.5, "ok": true, "none": null, "empty": {}, "list": [], "tags": ["a", "true", "12", "x: y", ""],
      "nested": {"deep": [{"a": 1, "b": [1, [2, 3]]}, {"c": "multi\nline"}]}, "кирилица": "значення"}"#;
    let (_d, doc) = open("a.json", src.as_bytes());
    let y = conv(&doc, Target::Yaml);
    assert!(y.starts_with("name: JView\n"), "{y}");
    assert!(y.contains("\n- \"true\"\n"), "{y}");
    let back = yaml_to_json(&y);
    let orig: serde_json::Value = serde_json::from_str(src).unwrap();
    assert_eq!(back, orig, "{y}");
}

#[test]
fn ndjson_to_yaml_documents() {
    let (_d, doc) = open("a.ndjson", b"{\"a\":1}\n{\"a\":2}\n");
    let y = conv(&doc, Target::Yaml);
    assert_eq!(y, "a: 1\n---\na: 2\n");
}

#[test]
fn xml_to_json_and_yaml() {
    let src = br#"<?xml version="1.0"?>
<catalog lang="uk">
  <!-- comment -->
  <book id="1"><title>Kobzar</title><year>1840</year></book>
  <book id="2"><title>Lisova pisnia</title><tag>a</tag><tag>b</tag></book>
  <empty/>
  <note>text &amp; more</note>
</catalog>"#;
    let (_d, doc) = open("c.xml", src);
    let j: serde_json::Value = serde_json::from_str(&conv(&doc, Target::Json)).unwrap();
    assert_eq!(j["catalog"]["@lang"], "uk");
    assert_eq!(j["catalog"]["book"][0]["@id"], "1");
    assert_eq!(j["catalog"]["book"][0]["title"], "Kobzar");
    assert_eq!(j["catalog"]["book"][1]["tag"][1], "b");
    assert!(j["catalog"]["empty"].is_null());
    assert_eq!(j["catalog"]["note"], "text & more");
    let y = yaml_to_json(&conv(&doc, Target::Yaml));
    assert_eq!(y, j);
}

#[test]
fn json_to_xml_and_back() {
    let src = r##"{"catalog": {"@lang": "uk", "book": [{"@id": "1", "title": "A & B"}, {"@id": "2", "title": "C"}], "note": {"@x": "1", "#text": "hi"}, "bad key": 5, "n": null}}"##;
    let (_d, doc) = open("a.json", src.as_bytes());
    let x = conv(&doc, Target::Xml);
    assert!(x.contains("<catalog lang=\"uk\">"), "{x}");
    assert!(x.contains("<title>A &amp; B</title>"), "{x}");
    assert!(x.contains("<note x=\"1\">hi</note>"), "{x}");
    assert!(x.contains("<bad_key>5</bad_key>"), "{x}");
    assert!(x.contains("<n/>"), "{x}");
    // XML должен разбираться и давать ту же структуру
    let (_d2, back) = open("b.xml", x.as_bytes());
    assert!(back.index.error.is_none(), "{x}");
    let j: serde_json::Value = serde_json::from_str(&conv(&back, Target::Json)).unwrap();
    assert_eq!(j["catalog"]["book"][1]["title"], "C");
    assert_eq!(j["catalog"]["note"]["#text"], "hi");
}

#[test]
fn json_array_to_xml_wraps_root() {
    let (_d, doc) = open("a.json", br#"[1, {"a": 2}, [3, 4]]"#);
    let x = conv(&doc, Target::Xml);
    let (_d2, back) = open("b.xml", x.as_bytes());
    assert!(back.index.error.is_none(), "{x}");
    assert!(x.contains("<root>\n  <item>1</item>\n  <item>\n    <a>2</a>\n  </item>\n"), "{x}");
    // несколько значений NDJSON — тоже в одном <root>
    let (_d3, nd) = open("a.ndjson", b"{\"a\":1}\n{\"a\":2}\n");
    let x = conv(&nd, Target::Xml);
    let (_d4, back) = open("c.xml", x.as_bytes());
    assert!(back.index.error.is_none(), "{x}");
}

#[test]
fn csv_opens_as_json() {
    let src = "name;age;city;;zip\nІван;42;\"Київ; центр\";x;01001\n\"Quote \"\"me\"\"\";-1.5;\"multi\nline\";;\n\n";
    let (_d, doc) = open("people.csv", src.as_bytes());
    assert_eq!(doc.source, Some(Source::Csv));
    let j: serde_json::Value = serde_json::from_slice(doc.data()).unwrap();
    assert_eq!(j[0]["name"], "Іван");
    assert_eq!(j[0]["age"], 42);
    assert_eq!(j[0]["city"], "Київ; центр");
    assert_eq!(j[0]["column 4"], "x");
    assert_eq!(j[0]["zip"], "01001");
    assert_eq!(j[1]["name"], "Quote \"me\"");
    assert_eq!(j[1]["age"], -1.5);
    assert_eq!(j[1]["city"], "multi\nline");
    assert_eq!(j.as_array().unwrap().len(), 2);
}

#[test]
fn tsv_and_excel_sep_line() {
    let (_d, doc) = open("a.tsv", b"a\tb\n1\t2\n");
    let j: serde_json::Value = serde_json::from_slice(doc.data()).unwrap();
    assert_eq!(j[0]["b"], 2);
    let (_d, doc) = open("b.csv", b"sep=|\nx|y\n1|z\n");
    let j: serde_json::Value = serde_json::from_slice(doc.data()).unwrap();
    assert_eq!(j[0]["y"], "z");
}

#[test]
fn node_conversion_and_names() {
    let (_d, doc) = open("a.json", br#"{"a": {"b": [1, 2]}}"#);
    let v = doc.view();
    let root = v.children(&v.root(), 0, 1).remove(0);
    let n = jview_core::outline::Node::Value { child: v.children(&v.container(root.value.start), 0, 1).remove(0), in_array: false };
    let mut out = Vec::new();
    export::export_node(&v, &n, ExportMode::Convert(Target::Yaml), &mut out, &mut |_, _| true).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "b:\n- 1\n- 2\n");
    assert_eq!(export::suggested_name("data.json", ExportMode::Convert(Target::Yaml), false), "data.yaml");
    assert_eq!(export::suggested_name("cfg.yaml", ExportMode::Pretty, false), "cfg.pretty.json");
}
