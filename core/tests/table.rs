//! Табличный вид и CSV.
use jview_core::outline::{self, Node};
use jview_core::table::Table;
use jview_core::*;

fn idx(data: &[u8]) -> Index {
    build_index(data, &mut |_, _| true).unwrap()
}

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

fn names(t: &Table) -> Vec<&str> {
    t.columns.iter().map(|c| c.name.as_str()).collect()
}

fn csv(t: &Table, v: &View, sep: u8) -> String {
    let mut out = Vec::new();
    assert!(t.export_csv(v, sep, false, &mut out, &mut |_, _| true).unwrap());
    String::from_utf8(out).unwrap()
}

#[test]
fn array_of_objects() {
    let src = r#"{"users": [
        {"id": 1, "name": "Анна", "addr": {"city": "Київ", "zip": "01001"}, "tags": ["a", "b"]},
        {"id": 2, "name": "Bob \"B\", Jr.", "extra": null},
        {"id": 3, "name": "line1\nline2", "addr": {"city": "Львів"}}
    ]}"#
    .as_bytes();
    let ix = idx(src);
    let v = View { data: src, idx: &ix };
    let users = walk(&v, &[0, 0]);
    let t = Table::for_node(&v, &users).unwrap();
    assert_eq!(names(&t), ["#", "id", "name", "addr.city", "addr.zip", "tags", "extra"]);
    assert_eq!(t.rows(), 3);
    let rows = t.row_children(&v, 0, 10);
    assert_eq!(t.cells(&v, &rows[0], 100), ["0", "1", "Анна", "Київ", "01001", "[\"a\",\"b\"]", ""]);
    assert_eq!(t.cells(&v, &rows[1], 100)[6], "null");
    assert_eq!(t.cells(&v, &rows[2], 100)[3], "Львів");
    let out = csv(&t, &v, b',');
    let lines: Vec<&str> = out.split("\r\n").collect();
    assert_eq!(lines[0], "#,id,name,addr.city,addr.zip,tags,extra");
    assert_eq!(lines[1], "0,1,Анна,Київ,01001,\"[\"\"a\"\",\"\"b\"\"]\",");
    assert_eq!(lines[2], "1,2,\"Bob \"\"B\"\", Jr.\",,,,null");
    assert!(out.contains("\"line1\nline2\""));
    let semi = csv(&t, &v, b';');
    assert!(semi.starts_with("#;id;name"));
    assert!(semi.contains("Bob \"\"B\"\", Jr.") && semi.contains(";\"Bob"));
    assert_eq!(t.row_offset(&v, 1).map(|o| v.path_string(&v.locate(o).path)), Some("$.users[1]".into()));
}

#[test]
fn ndjson_rows_from_any_line_and_scalars() {
    let src = b"{\"a\": 1, \"b\": \"x\"}\n{\"a\": 2, \"c\": true}\n7\n";
    let ix = idx(src);
    let v = View { data: src, idx: &ix };
    // выбрана строка-объект — таблица по всем строкам документа
    let t = Table::for_node(&v, &walk(&v, &[1])).unwrap();
    assert_eq!(names(&t), ["#", "value", "a", "b", "c"]);
    assert_eq!(t.rows(), 3);
    let rows = t.row_children(&v, 0, 3);
    assert_eq!(t.cells(&v, &rows[2], 50), ["2", "7", "", "", ""]);
    // массив чисел
    let src2 = b"[1, 2.5, \"s\"]";
    let ix2 = idx(src2);
    let v2 = View { data: src2, idx: &ix2 };
    let t2 = Table::for_node(&v2, &walk(&v2, &[0])).unwrap();
    assert_eq!(names(&t2), ["#", "value"]);
    assert_eq!(csv(&t2, &v2, b','), "#,value\r\n0,1\r\n1,2.5\r\n2,s\r\n");
}

#[test]
fn dictionary_of_records_and_group() {
    let src = br#"{"by_id": {"u1": {"n": 1}, "u2": {"n": 2}}}"#;
    let ix = idx(src);
    let v = View { data: src, idx: &ix };
    let t = Table::for_node(&v, &walk(&v, &[0, 0])).unwrap();
    let rows = t.row_children(&v, 0, 2);
    assert_eq!(t.cells(&v, &rows[1], 10), ["u2", "2"]);

    let mut s = String::from("[");
    for i in 0..2500 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"i\":{i}}}"));
    }
    s.push(']');
    let ix = idx(s.as_bytes());
    let v = View { data: s.as_bytes(), idx: &ix };
    let g = walk(&v, &[0, 2]);
    let t = Table::for_node(&v, &g).unwrap();
    assert_eq!(t.rows(), 500);
    let r = t.row_children(&v, 0, 1);
    assert_eq!(t.cells(&v, &r[0], 10), ["2000", "2000"]);
    let mut n = 0;
    let mut out = Vec::new();
    assert!(!t.export_csv(&v, b',', true, &mut out, &mut |_, _| {
        n += 1;
        false
    })
    .unwrap());
    assert!(out.starts_with(b"\xEF\xBB\xBF#,i"));
}

#[test]
fn xml_repeated_elements() {
    let src = br#"<lib x="1"><book id="1" lang="en"><title>A</title><price>8</price></book><book id="2"><title>B &amp; C</title><tag>t</tag></book></lib>"#;
    let ix = idx(src);
    let v = View { data: src, idx: &ix };
    let lib = walk(&v, &[0]);
    let t = Table::for_node(&v, &lib).unwrap();
    assert_eq!(names(&t), ["#", "@id", "@lang", "title", "price", "tag"]);
    assert_eq!(t.rows(), 2);
    let rows = t.row_children(&v, 0, 5);
    assert_eq!(t.cells(&v, &rows[1], 50), ["2", "2", "", "B & C", "", "t"]);
    assert_eq!(csv(&t, &v, b',').lines().count(), 3);
}

#[test]
fn not_a_table() {
    let src = br#"{"a": 1, "b": "x"}"#;
    let ix = idx(src);
    let v = View { data: src, idx: &ix };
    assert!(Table::for_node(&v, &walk(&v, &[0])).is_none());
    assert!(Table::for_node(&v, &walk(&v, &[0, 0])).is_none());
}
