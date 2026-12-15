use jview_core::validate::{self, Schema};
use jview_core::{infer, Document, OpenOptions};

fn open(text: &str, ext: &str) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(format!("doc.{ext}"));
    std::fs::write(&p, text).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    (dir, doc)
}

fn schema_of(text: &str, ext: &str) -> String {
    let (_d, doc) = open(text, ext);
    infer::infer(&doc.view(), "doc", &mut |_, _| true).unwrap()
}

/// Пути проблем при проверке `text` по схеме `schema`.
fn check(text: &str, ext: &str, schema: &str) -> Vec<String> {
    let (_d, doc) = open(text, ext);
    let s = Schema::from_bytes(schema.as_bytes()).unwrap();
    validate::validate(&doc.view(), &s, 1000, &mut |_, _| true).unwrap().problems.into_iter().map(|p| p.path).collect()
}

const USERS: &str = r#"{"users": [
  {"id": 1, "name": "Ann", "role": "admin", "email": "ann@example.com", "born": "1990-01-02", "score": 1.5, "tags": ["a"]},
  {"id": 2, "name": "Bob", "role": "user", "email": "bob@example.com", "born": "1985-12-31", "score": 2, "tags": []},
  {"id": 3, "name": "Cid", "role": "user", "email": "cid@example.com", "born": "2001-07-15", "score": null, "tags": ["b", "c"], "extra": true},
  {"id": 4, "name": "Dan", "role": "admin", "email": "dan@example.com", "born": "1979-03-03", "score": 0, "tags": ["d"]}
]}"#;

#[test]
fn json_schema_details() {
    let s = schema_of(USERS, "json");
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    let user = &v["properties"]["users"]["items"];
    assert_eq!(v["$schema"], "https://json-schema.org/draft/2020-12/schema");
    assert_eq!(user["type"], "object");
    assert_eq!(user["additionalProperties"], false);
    let req: Vec<&str> = user["required"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(req.contains(&"id") && req.contains(&"email") && !req.contains(&"extra"), "{req:?}");
    assert_eq!(user["properties"]["id"]["type"], "integer");
    assert_eq!(user["properties"]["id"]["minimum"], 0);
    assert_eq!(user["properties"]["email"]["format"], "email");
    assert_eq!(user["properties"]["born"]["format"], "date");
    assert_eq!(user["properties"]["role"]["enum"], serde_json::json!(["admin", "user"]));
    assert_eq!(user["properties"]["score"]["type"], serde_json::json!(["number", "null"]));
    assert_eq!(user["properties"]["tags"]["items"]["type"], "string");
    assert_eq!(user["properties"]["extra"]["type"], "boolean");
    // ключи идут в порядке появления
    assert!(s.find("\"id\"").unwrap() < s.find("\"name\"").unwrap());
}

#[test]
fn json_schema_round_trip_and_catches_changes() {
    let s = schema_of(USERS, "json");
    assert!(check(USERS, "json", &s).is_empty());
    let bad = USERS.replace("\"id\": 2", "\"id\": \"2\"").replace("\"role\": \"admin\", \"email\": \"dan", "\"role\": \"boss\", \"email\": \"dan");
    let p = check(&bad, "json", &s);
    assert!(p.contains(&"$.users[1].id".to_string()), "{p:?}");
    assert!(p.contains(&"$.users[3].role".to_string()), "{p:?}");
    let missing = USERS.replace("\"name\": \"Bob\", ", "");
    assert!(!check(&missing, "json", &s).is_empty());
}

#[test]
fn ndjson_and_dictionaries() {
    let nd = "{\"a\":1,\"b\":\"x\"}\n{\"a\":2}\n{\"a\":3,\"b\":\"y\"}\n";
    let s = schema_of(nd, "ndjson");
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["type"], "object");
    assert_eq!(v["required"], serde_json::json!(["a"]));
    assert!(check(nd, "ndjson", &s).is_empty());

    // объект с сотнями разных ключей — словарь: additionalProperties со схемой значения
    let mut dict = String::from("{");
    for i in 0..400 {
        if i > 0 {
            dict.push(',');
        }
        dict.push_str(&format!("\"k{i}\": {{\"n\": {i}}}"));
    }
    dict.push('}');
    let s = schema_of(&dict, "json");
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["additionalProperties"]["type"], "object");
    assert!(check(&dict, "json", &s).is_empty());
}

const CATALOG: &str = r#"<?xml version="1.0"?>
<catalog xmlns="urn:books" version="2">
  <book id="1" lang="en"><title>A</title><price>10.5</price><year>1999</year><tag>x</tag><tag>y</tag></book>
  <book id="2" lang="de"><title>B</title><price>7</price><tag>z</tag></book>
  <book id="3" lang="en"><title>C</title><price>3.25</price><year>2005</year><note>hi <b>there</b></note></book>
  <book id="4" lang="de"><title>D</title><price>1</price><year>2010</year></book>
</catalog>"#;

#[test]
fn xsd_details_and_round_trip() {
    let s = schema_of(CATALOG, "xml");
    assert!(s.contains("targetNamespace=\"urn:books\""), "{s}");
    assert!(s.contains("<xs:element name=\"book\" maxOccurs=\"unbounded\">"), "{s}");
    assert!(s.contains("<xs:element name=\"price\" type=\"xs:decimal\"/>"), "{s}");
    assert!(s.contains("<xs:element name=\"year\" type=\"xs:integer\" minOccurs=\"0\"/>"), "{s}");
    assert!(s.contains("<xs:element name=\"tag\" type=\"xs:string\" minOccurs=\"0\" maxOccurs=\"unbounded\"/>"), "{s}");
    assert!(s.contains("<xs:attribute name=\"id\" type=\"xs:integer\" use=\"required\"/>"), "{s}");
    assert!(s.contains("<xs:enumeration value=\"de\"/>"), "{s}");
    assert!(s.contains("mixed=\"true\""), "{s}");
    // порядок: title, price, year, tag, note
    let pos = |n: &str| s.find(&format!("name=\"{n}\"")).unwrap();
    assert!(pos("title") < pos("price") && pos("price") < pos("year") && pos("year") < pos("tag"));
    assert!(check(CATALOG, "xml", &s).is_empty(), "{:?}", check(CATALOG, "xml", &s));
    let bad = CATALOG.replace("<price>7</price>", "<price>seven</price>").replace("lang=\"en\"><title>C", "lang=\"fr\"><title>C");
    let p = check(&bad, "xml", &s);
    assert_eq!(p.len(), 2, "{p:?}");
}

#[test]
fn xsd_free_order_uses_choice() {
    let x = "<r><i><a/><b/></i><i><b/><a/></i></r>";
    let s = schema_of(x, "xml");
    assert!(s.contains("<xs:choice"), "{s}");
    assert!(check(x, "xml", &s).is_empty());
}

#[test]
fn names() {
    assert_eq!(infer::suggested_name("C:\\d\\data.json", false), "data.schema.json");
    assert_eq!(infer::suggested_name("log.ndjson.gz", false), "log.schema.json");
    assert_eq!(infer::suggested_name("/a/cat.xml", true), "cat.xsd");
}
