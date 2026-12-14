//! Сверка XML-индекса с эталонным парсером quick-xml на случайных документах.
use jview_core::outline::{self, Node};
use jview_core::*;
use quick_xml::events::Event;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Debug, PartialEq, Clone)]
enum N {
    El(String, Vec<(String, String)>, Vec<N>),
    Text(String),
    CData(String),
    Comment(String),
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn rand_text(r: &mut Rng) -> String {
    const P: &[&str] = &["abc", "Привіт", " ", "<", "&", "\"", "ёж", "x", "😀", "1.5"];
    let n = 1 + r.below(4);
    let s: String = (0..n).map(|_| P[r.below(P.len() as u64) as usize]).collect();
    if s.trim().is_empty() { "t".into() } else { s }
}

fn rand_node(r: &mut Rng, depth: u32) -> N {
    let names = ["item", "row", "a", "b-c", "ns:x", "данные"];
    if depth > 4 || r.below(3) == 0 {
        return match r.below(6) {
            0 => N::CData(format!("{}]]", rand_text(r)).replace("]]", "] ]")),
            1 => N::Comment(rand_text(r).replace("--", "- -")),
            _ => N::Text(rand_text(r).trim().to_string()),
        };
    }
    let name = names[r.below(names.len() as u64) as usize].to_string();
    let attrs = (0..r.below(3)).map(|i| (format!("a{i}"), rand_text(r))).collect();
    let big = depth < 2 && r.below(4) == 0;
    let n = if big { 200 + r.below(1500) } else { r.below(5) };
    let mut kids: Vec<N> = Vec::new();
    for _ in 0..n {
        let k = rand_node(r, if big { depth + 3 } else { depth + 1 });
        // два текста подряд склеились бы в один — разделяем элементом
        if let (Some(N::Text(_)), N::Text(_)) = (kids.last(), &k) {
            kids.push(N::El("sep".into(), vec![], vec![]));
        }
        kids.push(k);
    }
    N::El(name, attrs, kids)
}

fn write(n: &N, out: &mut String, pretty: bool, depth: usize) {
    let ind = if pretty { format!("\n{}", "  ".repeat(depth)) } else { String::new() };
    match n {
        N::El(name, attrs, kids) => {
            out.push_str(&format!("{ind}<{name}"));
            for (k, v) in attrs {
                out.push_str(&format!(" {k}=\"{}\"", esc(v)));
            }
            if kids.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                for k in kids {
                    write(k, out, pretty, depth + 1);
                }
                out.push_str(&format!("{ind}</{name}>"));
            }
        }
        N::Text(t) => out.push_str(&format!("{ind}{}", esc(t))),
        N::CData(t) => out.push_str(&format!("{ind}<![CDATA[{t}]]>")),
        N::Comment(t) => out.push_str(&format!("{ind}<!--{t}-->")),
    }
}

/// Дерево по эталонному парсеру.
fn parse_ref(xml: &str) -> Vec<N> {
    let mut rd = quick_xml::Reader::from_str(xml);
    let mut stack: Vec<N> = vec![N::El(String::new(), vec![], vec![])];
    let attrs_of = |e: &quick_xml::events::BytesStart| -> (String, Vec<(String, String)>) {
        let name = String::from_utf8(e.name().as_ref().to_vec()).unwrap();
        let attrs = e
            .attributes()
            .map(|a| {
                let a = a.unwrap();
                (String::from_utf8(a.key.as_ref().to_vec()).unwrap(), a.unescape_value().unwrap().into_owned())
            })
            .collect();
        (name, attrs)
    };
    let push = |stack: &mut Vec<N>, n: N| {
        if let Some(N::El(_, _, kids)) = stack.last_mut() {
            kids.push(n);
        }
    };
    loop {
        match rd.read_event().unwrap() {
            Event::Start(e) => {
                let (n, a) = attrs_of(&e);
                stack.push(N::El(n, a, vec![]));
            }
            Event::Empty(e) => {
                let (n, a) = attrs_of(&e);
                push(&mut stack, N::El(n, a, vec![]));
            }
            Event::End(_) => {
                let n = stack.pop().unwrap();
                push(&mut stack, n);
            }
            Event::Text(t) => {
                let s = t.unescape().unwrap().trim().to_string();
                if !s.is_empty() {
                    push(&mut stack, N::Text(s));
                }
            }
            Event::CData(t) => push(&mut stack, N::CData(String::from_utf8(t.into_inner().to_vec()).unwrap())),
            Event::Comment(t) => push(&mut stack, N::Comment(String::from_utf8(t.into_inner().to_vec()).unwrap().trim().to_string())),
            Event::Eof => break,
            _ => {}
        }
    }
    match stack.pop().unwrap() {
        N::El(_, _, kids) => kids,
        _ => unreachable!(),
    }
}

/// Дерево по нашему индексу (через публичный API, как его видит интерфейс).
fn rebuild(v: &View, n: &Node) -> N {
    let Node::Value { child, .. } = n else { panic!("группа") };
    let text = |c: &Child| match outline::value_text(v, &Node::Value { child: c.clone(), in_array: false }, usize::MAX) {
        s => s,
    };
    match child.kind {
        ValueKind::Element => {
            let mut attrs = vec![];
            let mut kids = vec![];
            // все дети, раскрывая группы
            let mut stack = outline::expand(v, n);
            stack.reverse();
            while let Some(k) = stack.pop() {
                match &k {
                    Node::Group { .. } => {
                        let mut e = outline::expand(v, &k);
                        e.reverse();
                        stack.extend(e);
                    }
                    Node::Value { child: c, .. } if c.kind == ValueKind::Attribute => {
                        attrs.push((v.key_text(c).unwrap(), text(c)));
                    }
                    _ => kids.push(rebuild(v, &k)),
                }
            }
            N::El(v.key_text(child).unwrap(), attrs, kids)
        }
        ValueKind::Text => N::Text(text(child).trim().to_string()),
        ValueKind::CData => N::CData(text(child)),
        ValueKind::Comment => N::Comment(text(child)),
        k => panic!("неожиданный узел {k:?}"),
    }
}

#[test]
fn xml_matches_reference_parser() {
    let mut r = Rng(0xD1B54A32D192ED03);
    let mut big = 0;
    for round in 0..40 {
        let root = loop {
            if let n @ N::El(..) = rand_node(&mut r, 0) {
                break n;
            }
        };
        let mut s = String::from("<?xml version=\"1.0\"?>\n<!-- top -->");
        write(&root, &mut s, round % 2 == 1, 0);
        let idx = jview_core::xml::build(s.as_bytes(), &mut |_, _| true).unwrap();
        assert!(idx.error.is_none(), "round {round}: {:?}", idx.error);
        big += idx.containers.len();
        let v = View { data: s.as_bytes(), idx: &idx };
        let ours: Vec<N> = outline::top_level(&v).iter().map(|n| rebuild(&v, n)).collect();
        let want = parse_ref(&s);
        assert_eq!(ours, want, "round {round}");
        // поиск по случайному месту: путь ведёт к узлу, содержащему смещение
        for k in 0..20 {
            let off = (r.next() as usize % s.len()) as u64;
            let loc = v.locate(off);
            if let Some(last) = loc.path.last() {
                assert!(last.value.start <= off || last.key.is_some_and(|kk| kk.start <= off), "round {round}/{k}");
            }
            let pos = outline::reveal_positions(&v, off);
            let mut list = outline::top_level(&v);
            for p in pos {
                let n = list[p].clone();
                list = outline::expand(&v, &n);
            }
        }
    }
    assert!(big > 5, "большие элементы почти не встретились: {big}");
}

#[test]
fn xml_paths_and_errors() {
    i18n::set_thread_lang(Some(i18n::Lang::Ru));
    let s = r#"<?xml version="1.0"?><root><a/><item id="1">x</item><item id="2"><name>Ї &amp; ё</name></item></root>"#;
    let idx = jview_core::xml::build(s.as_bytes(), &mut |_, _| true).unwrap();
    let v = View { data: s.as_bytes(), idx: &idx };
    let off = s.find("Ї").unwrap() as u64;
    let loc = v.locate(off);
    assert_eq!(v.path_string(&loc.path), "/root/item[2]/name[1]/text()");
    assert_eq!(loc.place, HitPlace::Value);
    let off = s.find("id=\"2\"").unwrap() as u64;
    assert_eq!(v.path_string(&v.locate(off).path), "/root/item[2]/@id");
    assert_eq!(v.locate(off).place, HitPlace::Key);
    let top = outline::top_level(&v);
    assert_eq!(top.len(), 1);
    assert_eq!(outline::label(&v, &top[0]), "root (3)");
    let kids = outline::expand(&v, &top[0]);
    assert_eq!(outline::label(&v, &kids[1]), "item id=\"1\": x");
    assert_eq!(outline::describe(&v, &kids[2]), "элемент, атрибутов: 1, вложенных: 1, 44 Б");

    let bad = "<a><b></a>";
    let idx = jview_core::xml::build(bad.as_bytes(), &mut |_, _| true).unwrap();
    let e = idx.error.unwrap();
    assert!(e.message.contains("</a>"), "{}", e.message);

    let mut out = vec![];
    jview_core::xml::pretty(b"<a x=\"1\"><b>t</b><c><d/></c><!--k--></a>", "  ", usize::MAX, &mut out);
    assert_eq!(String::from_utf8(out).unwrap(), "<a x=\"1\">\n  <b>t</b>\n  <c>\n    <d/>\n  </c>\n  <!--k-->\n</a>");
}
