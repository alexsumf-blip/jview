//! Запросы JSONPath и XPath.
use jview_core::query::{parse, run};
use jview_core::*;

fn q(data: &[u8], query: &str) -> Vec<String> {
    let idx = build_index(data, &mut |_, _| true).unwrap();
    let v = View { data, idx: &idx };
    let parsed = parse(query, idx.xml).unwrap_or_else(|e| panic!("{query}: {e}"));
    let mut out = Vec::new();
    let end = run(&v, &parsed, 100_000, &mut |_, _| true, &mut |h| out.push(nav_path(&v, h.offset)));
    assert_eq!(end, SearchEnd::Finished);
    out
}

fn nav_path(v: &View, off: u64) -> String {
    v.path_string(&v.locate(off).path)
}

const STORE: &str = r#"{"store": {
  "book": [
    {"category": "reference", "author": "Nigel Rees", "title": "Sayings", "price": 8.95},
    {"category": "fiction", "author": "Evelyn Waugh", "title": "Sword", "price": 12.99},
    {"category": "fiction", "author": "Herman Melville", "title": "Moby Dick", "isbn": "0-553", "price": 8.99},
    {"category": "fiction", "author": "Толкин", "title": "LOTR", "isbn": "0-395", "price": 22.99}
  ],
  "bicycle": {"color": "red", "price": 399, "my key": true}
}}"#;

#[test]
fn jsonpath_basics() {
    let s = STORE.as_bytes();
    assert_eq!(q(s, "$"), ["$"]);
    assert_eq!(q(s, "$.store.bicycle.color"), ["$.store.bicycle.color"]);
    assert_eq!(q(s, "store.bicycle['my key']"), ["$.store.bicycle[\"my key\"]"]);
    assert_eq!(q(s, "$.store.book[0].title"), ["$.store.book[0].title"]);
    assert_eq!(q(s, "$.store.book[-1].author"), ["$.store.book[3].author"]);
    assert_eq!(q(s, "$.store.book[*].author").len(), 4);
    assert_eq!(q(s, "$..author").len(), 4);
    assert_eq!(q(s, "$.store.*").len(), 2);
    assert_eq!(q(s, "$..price").len(), 5);
    assert_eq!(q(s, "$.store.book[0,2].price"), ["$.store.book[0].price", "$.store.book[2].price"]);
    assert_eq!(q(s, "$.store.book[1:3].title"), ["$.store.book[1].title", "$.store.book[2].title"]);
    assert_eq!(q(s, "$.store.book[::2].title"), ["$.store.book[0].title", "$.store.book[2].title"]);
    assert_eq!(q(s, "$.store.book[::-1].price")[0], "$.store.book[3].price");
    assert_eq!(q(s, "$.store.book[-2:]").len(), 2);
    assert_eq!(q(s, "$.store['book','bicycle']").len(), 2);
    assert!(q(s, "$.nothing.here").is_empty());
}

#[test]
fn jsonpath_filters() {
    let s = STORE.as_bytes();
    assert_eq!(q(s, "$.store.book[?(@.price < 10)].title"), ["$.store.book[0].title", "$.store.book[2].title"]);
    assert_eq!(q(s, "$..book[?@.isbn]").len(), 2);
    assert_eq!(q(s, "$..book[?!@.isbn]").len(), 2);
    assert_eq!(q(s, "$..book[?(@.category == 'fiction' && @.price > 20)].author"), ["$.store.book[3].author"]);
    assert_eq!(q(s, "$..book[?(@.author == \"Толкин\" || @.price == 8.95)]").len(), 2);
    assert_eq!(q(s, "$..[?(@.color == 'red')]"), ["$.store.bicycle"]);
    assert_eq!(q(s, "$..book[?length(@.title) > 5]").len(), 2);
    assert_eq!(q(s, "$.store[?length(@) == 4]"), ["$.store.book"]);
    assert_eq!(q(s, "$..book[?(@.price != 8.99)]").len(), 3);
}

#[test]
fn jsonpath_ndjson_and_escapes() {
    let s = b"{\"id\": 1, \"n\": \"a\"}\n{\"id\": 2, \"n\": \"\\u0062\"}\n{\"id\": 3}\n";
    assert_eq!(q(s, "$[1].id"), ["$[1].id"]);
    assert_eq!(q(s, "$[*].id").len(), 3);
    assert_eq!(q(s, "$..id").len(), 3);
    assert_eq!(q(s, "$[?(@.n == 'b')].id"), ["$[1].id"]);
    assert_eq!(q(s, "$[-1]"), ["$[2]"]);
    assert_eq!(q(s, "$").len(), 3);
}

#[test]
fn jsonpath_big_array_streams() {
    let mut s = String::from("{\"items\":[");
    for i in 0..50_000 {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"id\":{i},\"odd\":{}}}", i % 2 == 1));
    }
    s.push_str("]}");
    let hits = q(s.as_bytes(), "$.items[?(@.odd == true && @.id >= 49990)].id");
    assert_eq!(hits.len(), 5);
    assert_eq!(hits[0], "$.items[49991].id");
    assert_eq!(q(s.as_bytes(), "$.items[49999].id"), ["$.items[49999].id"]);
    // лимит и отмена
    let idx = build_index(s.as_bytes(), &mut |_, _| true).unwrap();
    let v = View { data: s.as_bytes(), idx: &idx };
    let p = parse("$..id", false).unwrap();
    let mut n = 0;
    assert!(matches!(run(&v, &p, 10, &mut |_, _| true, &mut |_| n += 1), SearchEnd::Limit(_)));
    assert_eq!(n, 10);
    assert_eq!(run(&v, &p, 1_000_000, &mut |_, _| false, &mut |_| {}), SearchEnd::Cancelled);
}

#[test]
fn jsonpath_errors() {
    for bad in ["$.", "$[", "$[?(@.a == )]", "$['x'", "$.a b", "$[1:2:0]", ""] {
        assert!(parse(bad, false).is_err(), "{bad}");
    }
}

const LIB: &str = r#"<?xml version="1.0"?>
<library>
  <book id="1" lang="en"><title>Sayings</title><price>8.95</price></book>
  <book id="2"><title>Sword</title><price>12.99</price><tag>war</tag></book>
  <!-- note -->
  <book id="3" lang="ru"><title>Война &amp; мир</title><price>22</price></book>
  <shelf><book id="4"><title>Inner</title></book></shelf>
</library>"#;

#[test]
fn xpath_basics() {
    let s = LIB.as_bytes();
    assert_eq!(q(s, "/library"), ["/library"]);
    assert_eq!(q(s, "/library/book").len(), 3);
    assert_eq!(q(s, "//book").len(), 4);
    assert_eq!(q(s, "book").len(), 4);
    assert_eq!(q(s, "/library/book[2]/title"), ["/library/book[2]/title[1]"]);
    assert_eq!(q(s, "/library/book[last()]/@id"), ["/library/book[3]/@id"]);
    assert_eq!(q(s, "/library/book[last()-1]/@id"), ["/library/book[2]/@id"]);
    assert_eq!(q(s, "//book/@id").len(), 4);
    assert_eq!(q(s, "/library/book[1]/@*").len(), 2);
    assert_eq!(q(s, "/library/*").len(), 4);
    assert_eq!(q(s, "//title/text()").len(), 4);
    assert_eq!(q(s, "/library/comment()").len(), 1);
    assert!(q(s, "/nothing").is_empty());
}

#[test]
fn xpath_predicates() {
    let s = LIB.as_bytes();
    assert_eq!(q(s, "//book[@id='3']/title"), ["/library/book[3]/title[1]"]);
    assert_eq!(q(s, "//book[@lang]").len(), 2);
    assert_eq!(q(s, "//book[not(@lang)]").len(), 2);
    assert_eq!(q(s, "//book[price > 10]/@id").len(), 2);
    assert_eq!(q(s, "//book[price < 10 or tag='war']").len(), 2);
    assert_eq!(q(s, "//book[title='Война & мир']"), ["/library/book[3]"]);
    assert_eq!(q(s, "//book[contains(title, 'Sw')]"), ["/library/book[2]"]);
    assert_eq!(q(s, "//book[starts-with(@lang, 'r')]/@id"), ["/library/book[3]/@id"]);
    assert_eq!(q(s, "//book[@id='2' and tag]").len(), 1);
    assert_eq!(q(s, "//shelf/book[1]/title"), ["/library/shelf[1]/book[1]/title[1]"]);
    assert_eq!(q(s, "/library[book/tag]"), ["/library"]);
    assert_eq!(q(s, "//book[.//title='Inner']/@id").len(), 1);
}

#[test]
fn xpath_errors() {
    for bad in ["/library/", "//book[", "//book[@id==2]", "//@", "/a[contains(@x)]"] {
        assert!(parse(bad, true).is_err(), "{bad}");
    }
}
