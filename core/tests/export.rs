//! Сохранение в файл: форматирование, сжатие, узлы, диапазоны, NDJSON, XML.
use jview_core::export::{export_document, export_node, node_span, suggested_name, ExportMode};
use jview_core::outline::{self, Node};
use jview_core::*;
use serde_json::Value;

fn index(data: &[u8]) -> Index {
    build_index(data, &mut |_, _| true).unwrap()
}

fn doc_out(data: &[u8], mode: ExportMode) -> String {
    let idx = index(data);
    let v = View { data, idx: &idx };
    let mut out = Vec::new();
    assert!(export_document(&v, mode, &mut out, &mut |_, _| true).unwrap());
    String::from_utf8(out).unwrap()
}

fn node_out(v: &View, n: &Node, mode: ExportMode) -> String {
    let mut out = Vec::new();
    assert!(export_node(v, n, mode, &mut out, &mut |_, _| true).unwrap());
    String::from_utf8(out).unwrap()
}

/// Узел по номерам детей от верхнего уровня (с учётом групп).
fn walk(v: &View, path: &[usize]) -> Node {
    let mut list = outline::top_level(v);
    let mut node = None;
    for &p in path {
        let n = list[p].clone();
        list = outline::expand(v, &n);
        node = Some(n);
    }
    node.unwrap()
}

#[test]
fn whole_document_pretty_minify_asis() {
    let src = br#"  {"a": [1, 2, {"b": "x, y: [z]"}], "c": {}, "d": "\"q\""}  "#;
    let pretty = doc_out(src, ExportMode::Pretty);
    assert!(pretty.starts_with("{\n  \"a\": [\n    1,"));
    assert!(pretty.ends_with("}\n"));
    let min = doc_out(src, ExportMode::Minify);
    assert_eq!(min, "{\"a\":[1,2,{\"b\":\"x, y: [z]\"}],\"c\":{},\"d\":\"\\\"q\\\"\"}\n");
    let orig: Value = serde_json::from_slice(src).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&pretty).unwrap(), orig);
    assert_eq!(serde_json::from_str::<Value>(&min).unwrap(), orig);
    assert_eq!(doc_out(src, ExportMode::AsIs).as_bytes(), src);
}

#[test]
fn ndjson_keeps_one_value_per_line() {
    let src = b"{\"a\": 1}\n{\"a\": [2, 3]}\n\n{\"a\": 4}\n";
    let min = doc_out(src, ExportMode::Minify);
    assert_eq!(min, "{\"a\":1}\n{\"a\":[2,3]}\n{\"a\":4}\n");
    let pretty = doc_out(src, ExportMode::Pretty);
    let stream: Vec<Value> = serde_json::Deserializer::from_str(&pretty).into_iter().map(|x| x.unwrap()).collect();
    assert_eq!(stream.len(), 3);
    assert_eq!(stream[1]["a"][1], 3);
}

#[test]
fn export_single_node_and_string() {
    let src = r#"{"meta": {"v": 1, "s": [true, null]}, "name": "Привет\n"}"#.as_bytes();
    let idx = index(src);
    let v = View { data: src, idx: &idx };
    let meta = walk(&v, &[0, 0]);
    assert_eq!(outline::node_path(&v, &meta), "$.meta");
    assert_eq!(node_out(&v, &meta, ExportMode::Minify), r#"{"v":1,"s":[true,null]}"#);
    assert_eq!(node_out(&v, &meta, ExportMode::Pretty), "{\n  \"v\": 1,\n  \"s\": [\n    true,\n    null\n  ]\n}\n");
    assert_eq!(node_out(&v, &meta, ExportMode::AsIs), r#"{"v": 1, "s": [true, null]}"#);
    let name = walk(&v, &[0, 1]);
    assert_eq!(node_out(&v, &name, ExportMode::Minify), r#""Привет\n""#);
}

#[test]
fn export_range_of_big_array_is_valid_json() {
    let mut s = String::from("{\"items\":[");
    for i in 0..2500 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"id\": {i}, \"tags\": [\"t{i}\"]}}"));
    }
    s.push_str("]}");
    let idx = index(s.as_bytes());
    let v = View { data: s.as_bytes(), idx: &idx };
    // $.items → вторая группа [1000 … 1999]
    let g = walk(&v, &[0, 0, 1]);
    assert!(matches!(g, Node::Group { from: 1000, to: 2000, .. }));
    for mode in [ExportMode::Pretty, ExportMode::Minify, ExportMode::AsIs] {
        let out = node_out(&v, &g, mode);
        let val: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{mode:?}: {e}\n{}", &out[..200]));
        let arr = val.as_array().unwrap();
        assert_eq!(arr.len(), 1000);
        assert_eq!(arr[0]["id"], 1000);
        assert_eq!(arr[999]["tags"][0], "t1999");
    }
    let sp = node_span(&v, &g).unwrap();
    assert!(v.raw(sp).starts_with(b"{\"id\": 1000"));
    assert!(v.raw(sp).ends_with(b"[\"t1999\"]}"));
}

#[test]
fn random_documents_roundtrip() {
    // псевдослучайные документы: pretty и minify дают тот же JSON
    let mut seed = 0x9E3779B97F4A7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..50 {
        let mut s = String::new();
        let mut depth = 0;
        let mut need_comma = false;
        s.push('[');
        for _ in 0..(next() % 300) {
            if need_comma {
                s.push_str(" ,\n ");
            }
            need_comma = true;
            match next() % 5 {
                0 if depth < 6 => {
                    s.push_str("[ ");
                    depth += 1;
                    need_comma = false;
                    continue;
                }
                1 => s.push_str(&format!("\"s{}\\\" ,]\"", next() % 100)),
                2 => s.push_str(&format!("{{ \"k\" : {} }}", next() % 1000)),
                _ => s.push_str("null"),
            }
            if depth > 0 && next() % 3 == 0 {
                s.push_str(" ]");
                depth -= 1;
            }
        }
        while depth > 0 {
            s.push(']');
            depth -= 1;
        }
        s.push(']');
        let orig: Value = serde_json::from_str(&s).unwrap_or_else(|e| panic!("{e}: {s}"));
        for mode in [ExportMode::Pretty, ExportMode::Minify] {
            let out = doc_out(s.as_bytes(), mode);
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), orig, "{mode:?}");
        }
    }
}

#[test]
fn cancel_and_progress() {
    let mut s = String::from("[");
    for i in 0..400_000 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"n\":{i}}}"));
    }
    s.push(']');
    let idx = index(s.as_bytes());
    let v = View { data: s.as_bytes(), idx: &idx };
    let mut calls = 0;
    let mut out = Vec::new();
    let r = export_document(&v, ExportMode::Pretty, &mut out, &mut |d, t| {
        assert!(d <= t);
        calls += 1;
        calls < 2
    })
    .unwrap();
    assert!(!r, "должно отмениться");
    let mut last = (0, 0);
    let mut out = Vec::new();
    assert!(export_document(&v, ExportMode::Minify, &mut out, &mut |d, t| {
        last = (d, t);
        true
    })
    .unwrap());
    assert_eq!(out.len(), s.len() + 1); // + перевод строки в конце
    assert_eq!(last.1, s.len() as u64);
}

#[test]
fn write_errors_are_reported() {
    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let src = b"{\"a\": 1}";
    let idx = index(src);
    let v = View { data: src, idx: &idx };
    let e = export_document(&v, ExportMode::Pretty, &mut Broken, &mut |_, _| true).unwrap_err();
    assert_eq!(e.to_string(), "disk full");
}

#[test]
fn xml_pretty_and_compact() {
    let src = b"<?xml version=\"1.0\"?>\n<a x=\"1\">\n   <b>t</b>   <c><d/></c><!--k--></a>";
    let pretty = doc_out(src, ExportMode::Pretty);
    assert_eq!(pretty, "<?xml version=\"1.0\"?>\n<a x=\"1\">\n  <b>t</b>\n  <c>\n    <d/>\n  </c>\n  <!--k-->\n</a>\n");
    let min = doc_out(src, ExportMode::Minify);
    assert_eq!(min, "<?xml version=\"1.0\"?><a x=\"1\"><b>t</b><c><d/></c><!--k--></a>\n");
    let idx = index(src);
    let v = View { data: src, idx: &idx };
    let top = outline::top_level(&v);
    let root = &top[outline::main_root(&v, &top).unwrap()];
    let kids = outline::expand(&v, root);
    // дети <a>: атрибут x, затем <b>, <c>, комментарий
    let labels: Vec<String> = kids.iter().map(|n| outline::label(&v, n)).collect();
    let c = kids.iter().zip(&labels).find(|(_, l)| l.contains('c') && !l.contains('k')).map(|(n, _)| n).unwrap_or_else(|| panic!("{labels:?}"));
    assert_eq!(node_out(&v, c, ExportMode::Pretty), "<c>\n  <d/>\n</c>\n");
    assert_eq!(node_out(&v, &kids[0], ExportMode::Pretty), "1");
}

#[test]
fn names() {
    assert_eq!(suggested_name("data.json", ExportMode::Pretty, false), "data.pretty.json");
    assert_eq!(suggested_name("log.ndjson", ExportMode::Minify, false), "log.min.ndjson");
    assert_eq!(suggested_name("noext", ExportMode::AsIs, true), "noext.part.xml");
}
