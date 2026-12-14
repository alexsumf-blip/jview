//! Статистика по файлу.
use jview_core::stats::{compute, report};
use jview_core::*;

fn stats(data: &[u8]) -> stats::Stats {
    let idx = build_index(data, &mut |_, _| true).unwrap();
    let v = View { data, idx: &idx };
    compute(&v, &mut |_, _| true).unwrap()
}

#[test]
fn json_counts() {
    let src = br#"{"users": [{"id": 1, "name": "a", "ok": true, "x": null}, {"id": 2, "name": "bb", "ok": false, "tags": [1, 2.5, -3e2]}], "meta": {"id": "m"}}"#;
    let st = stats(src);
    assert_eq!(st.objects, 4);
    assert_eq!(st.arrays, 2);
    assert_eq!(st.strings, 3);
    assert_eq!(st.numbers, 5);
    assert_eq!(st.bools, 2);
    assert_eq!(st.nulls, 1);
    assert_eq!(st.keys, 11);
    assert_eq!(st.max_depth, 4);
    assert_eq!(st.top_values, 1);
    assert_eq!(st.top_keys[0], ("id".to_string(), 3));
    assert_eq!(st.heavy[0].path, "$");
    assert_eq!(st.heavy[1].path, "$.users");
    assert_eq!(st.heavy[0].end - st.heavy[0].start, src.len() as u64);
    assert_eq!(st.longest[0].path, "$.users[1].tags");
    assert_eq!(st.longest[0].items, 3);
    jview_core::i18n::set_thread_lang(Some(jview_core::i18n::Lang::Ru));
    let r = report(&st);
    assert!(r.contains("Максимальная глубина: 4"), "{r}");
    assert!(r.contains("$.users[1].tags"), "{r}");
}

#[test]
fn ndjson_lines_and_escaped_keys() {
    let src = b"{\"a\\u0062\": 1}\n{\"ab\": [1,2,3,4]}\n[]\n";
    let st = stats(src);
    assert_eq!(st.top_values, 3);
    assert_eq!(st.top_keys, vec![("ab".to_string(), 2)]);
    assert_eq!(st.longest[0].path, "$[1].ab");
}

#[test]
fn big_array_and_cancel() {
    let mut s = String::from("[");
    for i in 0..300_000 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"k{}\":[{i}]}}", i % 7));
    }
    s.push(']');
    let st = stats(s.as_bytes());
    assert_eq!(st.objects, 300_000);
    assert_eq!(st.arrays, 300_001);
    assert_eq!(st.longest[0].items, 300_000);
    assert_eq!(st.top_keys.len(), 7);
    assert_eq!(st.distinct_keys, 7);
    let idx = build_index(s.as_bytes(), &mut |_, _| true).unwrap();
    let v = View { data: s.as_bytes(), idx: &idx };
    assert!(compute(&v, &mut |_, _| false).is_none());
}

#[test]
fn xml_counts() {
    let src = b"<?xml version=\"1.0\"?>\n<lib a=\"1\"><book id=\"1\"><t>x</t></book><book id=\"2\"><t>y</t><![CDATA[z]]></book><!--c--></lib>";
    let st = stats(src);
    assert!(st.xml);
    assert_eq!(st.elements, 5);
    assert_eq!(st.attributes, 3);
    assert_eq!(st.texts, 2);
    assert_eq!(st.cdata, 1);
    assert_eq!(st.comments, 1);
    assert_eq!(st.max_depth, 3);
    assert_eq!(st.top_keys[0], ("book".to_string(), 2));
    assert_eq!(st.top_keys[1], ("t".to_string(), 2));
    assert_eq!(st.heavy[0].path, "/lib");
    assert_eq!(st.longest[0].path, "/lib");
    assert_eq!(st.longest[0].items, 4);
}

#[test]
fn xml_many_children_order() {
    let mut s = String::from("<r>");
    for i in 0..3000 {
        s.push_str(&format!("<i n=\"{i}\"><v>{i}</v></i>"));
    }
    s.push_str("</r>");
    let st = stats(s.as_bytes());
    assert_eq!(st.elements, 6001);
    assert_eq!(st.attributes, 3000);
    assert_eq!(st.longest[0].items, 3000);
}

#[test]
fn same_shape_branches_are_collapsed() {
    assert_eq!(stats::generalize("$.a[12].b[3]"), "$.a[*].b[*]");
    assert_eq!(stats::generalize("$[\"x[1]\"][0]"), "$[\"x[1]\"][*]");
    assert_eq!(stats::generalize("/r/i[25]/@n"), "/r/i[*]/@n");
    let mut s = String::from("{\"big\": [");
    for i in 0..500 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"t\": [{}]}}", vec!["1"; i % 9 + 1].join(",")));
    }
    s.push_str("], \"small\": [1, 2, 3, 4, 5]}");
    let st = stats(s.as_bytes());
    let paths: Vec<&str> = st.longest.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths, vec!["$.big", "$.big[8].t", "$.small"]);
    let heavy: Vec<&str> = st.heavy.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(heavy[..2], ["$", "$.big"]);
    assert_eq!(heavy.len(), 4);
}
