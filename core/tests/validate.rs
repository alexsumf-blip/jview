use jview_core::validate::{self, Schema};
use jview_core::{Document, OpenOptions};

fn run(doc_text: &str, ext: &str, schema: &str) -> Vec<(String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join(format!("doc.{ext}"));
    std::fs::write(&p, doc_text).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    let s = Schema::from_bytes(schema.as_bytes()).unwrap();
    let r = validate::validate(&doc.view(), &s, 1000, &mut |_, _| true).unwrap();
    r.problems.into_iter().map(|p| (p.path, p.message)).collect()
}

fn paths(v: &[(String, String)]) -> Vec<&str> {
    v.iter().map(|x| x.0.as_str()).collect()
}

const USER_SCHEMA: &str = r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "type": "object",
  "required": ["users"],
  "properties": {
    "users": {"type": "array", "items": {"$ref": "#/$defs/user"}, "minItems": 1}
  },
  "additionalProperties": false,
  "$defs": {
    "user": {
      "type": "object",
      "required": ["id", "name"],
      "properties": {
        "id": {"type": "integer", "minimum": 1},
        "name": {"type": "string", "minLength": 2, "pattern": "^[A-Z]"},
        "email": {"type": "string", "format": "email"},
        "role": {"enum": ["admin", "user"]},
        "tags": {"type": "array", "uniqueItems": true, "items": {"type": "string"}}
      },
      "additionalProperties": false
    }
  }
}"##;

#[test]
fn json_valid_document() {
    let d = r#"{"users":[{"id":1,"name":"Ann","email":"a@b.cc","role":"admin","tags":["x","y"]},{"id":2.0,"name":"Bob"}]}"#;
    assert!(run(d, "json", USER_SCHEMA).is_empty());
}

#[test]
fn json_problems() {
    let d = r#"{"users":[{"id":0,"name":"ann","email":"nope","role":"root","tags":["x","x"],"extra":1},{"name":"B"},"oops"],"more":1}"#;
    let r = run(d, "json", USER_SCHEMA);
    let p = paths(&r);
    for want in [
        "$.users[0].id",
        "$.users[0].name",
        "$.users[0].email",
        "$.users[0].role",
        "$.users[0].tags[1]",
        "$.users[0].extra",
        "$.users[1]",
        "$.users[1].name",
        "$.users[2]",
        "$.more",
    ] {
        assert!(p.contains(&want), "нет {want} в {r:#?}");
    }
    // у $.users[1] нет id
    assert!(r.iter().any(|(p, m)| p == "$.users[1]" && m.contains("id")), "{r:#?}");
}

#[test]
fn json_combinators_and_ndjson() {
    let schema = r#"{
      "oneOf": [
        {"type": "object", "properties": {"kind": {"const": "a"}, "x": {"type": "number"}}, "required": ["kind", "x"]},
        {"type": "object", "properties": {"kind": {"const": "b"}, "y": {"type": "string"}}, "required": ["kind", "y"]}
      ],
      "if": {"properties": {"kind": {"const": "a"}}}, "then": {"properties": {"x": {"maximum": 10}}}
    }"#;
    let d = "{\"kind\":\"a\",\"x\":5}\n{\"kind\":\"b\",\"y\":\"s\"}\n{\"kind\":\"c\"}\n{\"kind\":\"a\",\"x\":50}\n";
    let r = run(d, "ndjson", schema);
    assert_eq!(paths(&r), vec!["$[2]", "$[3].x"], "{r:#?}");
}

#[test]
fn json_draft7_tuple_and_dependencies() {
    let schema = r#"{"type":"array","items":[{"type":"string"},{"type":"number"}],"additionalItems":false,
                     "contains":{"type":"number"}}"#;
    let r = run(r#"["a", 1, true]"#, "json", schema);
    assert_eq!(paths(&r), vec!["$[2]"], "{r:#?}");
    let schema = r#"{"dependencies":{"card":["billing"]},"propertyNames":{"maxLength":5}}"#;
    let r = run(r#"{"card":1,"toolongname":2}"#, "json", schema);
    assert_eq!(r.len(), 2, "{r:#?}");
}

const XSD: &str = r#"<?xml version="1.0"?>
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="catalog">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="book" type="Book" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute name="version" type="xs:decimal" use="required"/>
    </xs:complexType>
  </xs:element>
  <xs:complexType name="Book">
    <xs:sequence>
      <xs:element name="title" type="xs:string"/>
      <xs:element name="year" type="Year" minOccurs="0"/>
      <xs:choice>
        <xs:element name="author" type="xs:string" maxOccurs="3"/>
        <xs:element name="editor" type="xs:string"/>
      </xs:choice>
    </xs:sequence>
    <xs:attribute name="id" type="xs:positiveInteger" use="required"/>
    <xs:attribute name="lang">
      <xs:simpleType>
        <xs:restriction base="xs:string">
          <xs:enumeration value="en"/>
          <xs:enumeration value="ru"/>
        </xs:restriction>
      </xs:simpleType>
    </xs:attribute>
  </xs:complexType>
  <xs:simpleType name="Year">
    <xs:restriction base="xs:integer">
      <xs:minInclusive value="1450"/>
      <xs:maxInclusive value="2100"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

#[test]
fn xsd_valid() {
    let d = r#"<?xml version="1.0"?>
<catalog version="1.0">
  <book id="1" lang="en"><title>A</title><year>2001</year><author>X</author><author>Y</author></book>
  <book id="2"><title>B</title><editor>Z</editor></book>
</catalog>"#;
    let r = run(d, "xml", XSD);
    assert!(r.is_empty(), "{r:#?}");
}

#[test]
fn xsd_problems() {
    let d = r#"<catalog>
  <book id="0" lang="de"><title>A</title><year>1200</year><author>X</author></book>
  <book id="2"><year>2000</year><editor>Z</editor><extra/></book>
  <book id="3" color="red"><title>C</title></book>
  <magazine/>
</catalog>"#;
    let r = run(d, "xml", XSD);
    let p = paths(&r);
    for want in [
        "/catalog",                 // нет version
        "/catalog/book[1]/@id",     // 0 не positiveInteger
        "/catalog/book[1]/@lang",   // не из списка
        "/catalog/book[1]/year[1]", // меньше 1450
        "/catalog/book[3]/@color",  // не объявлен
        "/catalog/magazine[1]",     // неожиданный
    ] {
        assert!(p.contains(&want), "нет {want} в {r:#?}");
    }
    // во второй книге нет title, а в конце лишний extra
    assert!(r.iter().any(|(p, m)| p.starts_with("/catalog/book[2]") && m.contains("title")), "{r:#?}");
    assert!(r.iter().any(|(p, _)| p == "/catalog/book[2]/extra[1]"), "{r:#?}");
    // в третьей нет ни author, ни editor
    assert!(r.iter().any(|(p, m)| p.starts_with("/catalog/book[3]") && m.contains("author")), "{r:#?}");
}

#[test]
fn wrong_schema_kind_and_bad_schema() {
    let r = run("<a/>", "xml", r#"{"type":"object"}"#);
    assert_eq!(r.len(), 1);
    assert!(Schema::from_bytes(b"{oops").is_err());
    assert!(Schema::from_bytes(b"<notaschema/>").is_err());
}

#[test]
fn limit_and_cancel() {
    let d = format!("[{}]", (0..5000).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.json");
    std::fs::write(&p, &d).unwrap();
    let doc = Document::open(&p, &OpenOptions::default(), &mut |_, _, _| true).unwrap();
    let s = Schema::from_bytes(br#"{"items":{"type":"string"}}"#).unwrap();
    let r = validate::validate(&doc.view(), &s, 100, &mut |_, _| true).unwrap();
    assert_eq!(r.problems.len(), 100);
    assert!(r.truncated);
    assert!(validate::validate(&doc.view(), &s, 100_000, &mut |_, _| false).is_err());
}
