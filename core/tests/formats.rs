use jview_core::convert::Source;
use jview_core::{Document, OpenOptions};

fn open(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    (dir, doc)
}

fn json(doc: &Document) -> serde_json::Value {
    let text = std::str::from_utf8(doc.data()).unwrap();
    // несколько документов — по строке на каждый
    let vals: Vec<serde_json::Value> = serde_json::Deserializer::from_str(text).into_iter().map(|v| v.unwrap()).collect();
    if vals.len() == 1 { vals.into_iter().next().unwrap() } else { serde_json::Value::Array(vals) }
}

#[test]
fn yaml_basic() {
    let src = "# comment\nname: JView\nversion: 0.5\ncount: 12\nok: true\nnothing: ~\nlist:\n  - a\n  - 2\nnested:\n  key: value\n  1: one\nanchor: &x {a: 1}\nalias: *x\ninf: .inf\n";
    let (_d, doc) = open("cfg.yaml", src.as_bytes());
    assert_eq!(doc.source, Some(Source::Yaml));
    assert_eq!(doc.format_name(), "YAML");
    assert!(doc.index.error.is_none());
    let v = json(&doc);
    assert_eq!(v["name"], "JView");
    assert_eq!(v["version"], 0.5);
    assert_eq!(v["count"], 12);
    assert_eq!(v["ok"], true);
    assert!(v["nothing"].is_null());
    assert_eq!(v["list"][1], 2);
    assert_eq!(v["nested"]["1"], "one");
    assert_eq!(v["alias"]["a"], 1);
    assert_eq!(v["inf"], "Infinity");
    // порядок ключей сохраняется
    let text = std::str::from_utf8(doc.data()).unwrap();
    assert!(text.find("\"name\"").unwrap() < text.find("\"alias\"").unwrap());
}

#[test]
fn yaml_multi_documents_and_sniff() {
    let (_d, doc) = open("stream.txt", b"---\na: 1\n---\na: 2\n");
    assert_eq!(doc.source, Some(Source::Yaml));
    assert_eq!(doc.index.root.child_count, 2);
}

#[test]
fn yaml_error_reported() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("bad.yml");
    std::fs::write(&p, b"a: [1, 2\nb: c\n").unwrap();
    let e = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).err().unwrap();
    assert!(e.to_string().contains("YAML"), "{e}");
}

#[test]
fn toml_basic() {
    let src = b"title = \"Example\"\n[owner]\nname = \"Tom\"\ndob = 1979-05-27T07:32:00-08:00\n[[products]]\nname = \"Hammer\"\nsku = 738594937\n[[products]]\nname = \"Nail\"\nprice = 0.5\n";
    let (_d, doc) = open("Cargo.toml", src);
    assert_eq!(doc.source, Some(Source::Toml));
    let v = json(&doc);
    assert_eq!(v["title"], "Example");
    assert_eq!(v["owner"]["dob"], "1979-05-27T07:32:00-08:00");
    assert_eq!(v["products"][0]["sku"], 738594937);
    assert_eq!(v["products"][1]["price"], 0.5);
    let text = std::str::from_utf8(doc.data()).unwrap();
    assert!(text.find("\"title\"").unwrap() < text.find("\"owner\"").unwrap());
}

#[test]
fn json5_by_extension() {
    let src = "// comment\n{\n  unquoted: 'single \\'q\\'',\n  \"trailing\": [1, 2, 3,],\n  hex: 0xFF, pos: +1, half: .5, five: 5.,\n  inf: -Infinity, nan: NaN,\n  /* block\n comment */ multi: 'a\\\n b',\n  кириллица: \"ok\",\n}\n";
    let (_d, doc) = open("conf.json5", src.as_bytes());
    assert_eq!(doc.source, Some(Source::Json5));
    assert!(doc.index.error.is_none(), "{:?}", doc.index.error);
    let v = json(&doc);
    assert_eq!(v["unquoted"], "single 'q'");
    assert_eq!(v["trailing"], serde_json::json!([1, 2, 3]));
    assert_eq!(v["hex"], 255);
    assert_eq!(v["pos"], 1);
    assert_eq!(v["half"], 0.5);
    assert_eq!(v["five"], 5.0);
    assert_eq!(v["inf"], "-Infinity");
    assert_eq!(v["nan"], "NaN");
    assert_eq!(v["multi"], "a b");
    assert_eq!(v["кириллица"], "ok");
}

#[test]
fn jsonc_in_json_file_is_retried() {
    // tsconfig.json и settings.json VS Code: комментарии и запятые в конце
    let src = b"{\n  // compiler\n  \"strict\": true, /* yes */\n  \"paths\": [\"a\",],\n}\n";
    let (_d, doc) = open("tsconfig.json", src);
    assert_eq!(doc.source, Some(Source::Json5));
    assert!(doc.index.error.is_none());
    assert_eq!(json(&doc)["strict"], true);
}

#[test]
fn broken_json_is_repaired() {
    let (_d, doc) = open("bad.json", b"{\"a\": 1, \"b\": }");
    assert_eq!(doc.source, None);
    assert!(doc.index.error.is_none());
    assert_eq!(doc.format_name(), "JSON");
    assert_eq!(doc.repairs.len(), 1);
    assert_eq!((doc.repairs[0].line, doc.repairs[0].col), (1, 15));
    assert!(json(&doc)["b"].is_null());
    assert!(jview_core::edit::check_document(&doc).is_err());
    // обрезанный файл
    let (_d, doc) = open("cut.json", b"[{\"id\": 1}, {\"id\": 2, \"name\": \"Ann");
    assert!(doc.index.error.is_none());
    assert_eq!(json(&doc)[1]["name"], "Ann");
    assert!(doc.repairs_text(10).contains('•'));
}

#[test]
fn unrepairable_json_shows_context() {
    let mut src = b"{\"a\": 1,\n \"b\": ".to_vec();
    src.extend(std::iter::repeat_n(b'@', 20_000));
    let (_d, doc) = open("bad.json", &src);
    assert!(doc.index.error.is_some());
    assert!(doc.repairs.is_empty());
    let c = doc.error_context().unwrap();
    assert_eq!(c.line, 2);
    assert!(c.snippet.contains('^'));
}

#[test]
fn converted_files_are_not_editable() {
    let (_d, doc) = open("a.yaml", b"a: 1\n");
    assert!(jview_core::edit::check_document(&doc).is_err());
}

#[test]
fn yaml_inside_gzip() {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(b"a: [1, 2]\n").unwrap();
    let (_d, doc) = open("data.yaml.gz", &gz.finish().unwrap());
    assert_eq!(doc.source, Some(Source::Yaml));
    assert_eq!(json(&doc)["a"][1], 2);
}

#[test]
fn html_page() {
    let page = "<!DOCTYPE html>\n<html><head><title>Shop</title>\n<meta property=\"og:type\" content=\"product\">\n<script type=\"application/ld+json\">\n{\"@context\": \"https://schema.org\", \"@type\": \"Product\", \"name\": \"Kettle\"}\n</script>\n<script>window.__INITIAL_STATE__ = {\"cart\": {\"items\": 3}};</script>\n</head><body></body></html>";
    // по имени файла
    let (_d, doc) = open("shop.html", page.as_bytes());
    assert_eq!(doc.source, Some(Source::Html));
    assert_eq!(doc.format_name(), "HTML");
    let v = json(&doc);
    assert_eq!(v["page"]["title"], "Shop");
    assert_eq!(v["json-ld"][0]["name"], "Kettle");
    assert_eq!(v["open-graph"]["og:type"], "product");
    assert_eq!(v["scripts"]["window.__INITIAL_STATE__"]["cart"]["items"], 3);
    // по содержимому (без расширения, например загруженное по адресу)
    let (_d, doc) = open("download", page.as_bytes());
    assert_eq!(doc.source, Some(Source::Html));
}
