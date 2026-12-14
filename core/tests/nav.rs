//! История переходов и закладки.
use jview_core::nav::{node_offset, path_at, Bookmarks, History};
use jview_core::outline::{self, Node};
use jview_core::*;

#[test]
fn history_like_browser() {
    let mut h = History::new();
    assert!(!h.can_back() && !h.can_forward());
    h.visit(1);
    h.visit(2);
    h.visit(2); // повтор не пишется
    h.visit(3);
    assert_eq!(h.back(), Some(2));
    assert_eq!(h.back(), Some(1));
    assert_eq!(h.back(), None);
    assert_eq!(h.forward(), Some(2));
    h.visit(10); // «вперёд» (3) отбрасывается
    assert!(!h.can_forward());
    assert_eq!(h.back(), Some(2));
    assert_eq!(h.forward(), Some(10));
    for i in 0..1000 {
        h.visit(100 + i);
    }
    let mut n = 0;
    while h.back().is_some() {
        n += 1;
    }
    assert_eq!(n, 199);
}

#[test]
fn bookmarks_toggle_save_load() {
    let mut b = Bookmarks::default();
    assert!(b.toggle("C:\\a.json", 100, 5, "$.x"));
    assert!(b.toggle("C:\\a.json", 100, 9, "$[\"t\tab\"]"));
    assert!(b.toggle("/b.json", 7, 0, "$"));
    assert!(b.contains("C:\\a.json", 9));
    let text = b.serialize();
    let back = Bookmarks::parse(&text);
    assert_eq!(back.list("C:\\a.json").len(), 2);
    assert_eq!(back.list("C:\\a.json")[1].path, "$[\"t ab\"]");
    assert_eq!(back.list("/b.json")[0].offset, 0);
    assert!(!b.toggle("C:\\a.json", 100, 5, "$.x"));
    assert_eq!(b.list("C:\\a.json").len(), 1);
    b.remove("C:\\a.json", 9);
    assert!(b.list("C:\\a.json").is_empty());
    assert!(!b.serialize().contains("a.json"));
    assert_eq!(Bookmarks::parse("мусор\nB\t1\t$\nF\tx\ty\n"), Bookmarks::default());
}

fn find(v: &View, label: &str) -> Node {
    // обход в ширину по первым уровням
    let mut queue = outline::top_level(v);
    while let Some(n) = queue.first().cloned() {
        queue.remove(0);
        if outline::label(v, &n) == label {
            return n;
        }
        queue.extend(outline::expand(v, &n));
    }
    panic!("нет узла {label}");
}

#[test]
fn offsets_reveal_the_same_node_and_validate() {
    let src = br#"{"a": {"b": [10, 20, {"c": "x"}]}, "d": 1}"#;
    let idx = build_index(src, &mut |_, _| true).unwrap();
    let v = View { data: src, idx: &idx };
    for label in ["a: {1}", "b: [3]", "[1] 20", "c: \"x\"", "d: 1"] {
        let n = find(&v, label);
        let off = node_offset(&v, &n).unwrap();
        // по смещению дерево раскрывается до того же узла
        let mut list = outline::top_level(&v);
        let mut got = None;
        for p in outline::reveal_positions(&v, off) {
            let x = list[p].clone();
            list = outline::expand(&v, &x);
            got = Some(x);
        }
        assert_eq!(outline::label(&v, &got.unwrap()), label);
        assert_eq!(path_at(&v, off), outline::node_path(&v, &n));
    }
    let off_c = node_offset(&v, &find(&v, "c: \"x\"")).unwrap();
    let mut b = Bookmarks::default();
    b.toggle("f", 999, off_c, "$.a.b[2].c");
    b.toggle("f", 999, 1, "$.zzz");
    // размер другой — закладки проверяются по пути
    assert_eq!(b.validate("f", src.len() as u64, &v), 1);
    assert_eq!(b.list("f").len(), 1);
    assert_eq!(b.validate("f", src.len() as u64, &v), 0);
}

#[test]
fn group_offset_is_first_item() {
    let mut s = String::from("[");
    for i in 0..1500 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&i.to_string());
    }
    s.push(']');
    let idx = build_index(s.as_bytes(), &mut |_, _| true).unwrap();
    let v = View { data: s.as_bytes(), idx: &idx };
    let top = outline::top_level(&v);
    let groups = outline::expand(&v, &top[0]);
    let off = node_offset(&v, &groups[1]).unwrap();
    assert_eq!(path_at(&v, off), "$[1000]");
}
