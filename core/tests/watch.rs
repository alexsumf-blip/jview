use jview_core::outline::{self, Node};
use jview_core::watch::Change;
use jview_core::{Document, OpenOptions};
use std::io::Write;
use std::path::Path;

fn open(p: &Path) -> Document {
    Document::open(p, &OpenOptions::default(), &mut |_, _, _| true).unwrap()
}

/// Пройти по позициям от верхнего уровня и вернуть узел.
fn walk(doc: &Document, pos: &[usize]) -> Node {
    let v = doc.view();
    let mut list = outline::top_level(&v);
    let mut node = None;
    for (k, &p) in pos.iter().enumerate() {
        let n = list[p].clone();
        if k + 1 < pos.len() {
            list = outline::expand(&v, &n);
        }
        node = Some(n);
    }
    node.unwrap()
}

fn label(doc: &Document, n: &Node) -> String {
    outline::label(&doc.view(), n)
}

#[test]
fn appended_and_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("log.ndjson");
    std::fs::write(&p, "{\"a\":1}\n{\"a\":2}\n").unwrap();
    let doc = open(&p);
    assert_eq!(doc.changed(), Change::Same);

    // дописали строку (пока файл открыт — так пишут логи)
    std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"a\":3}\n").unwrap();
    assert_eq!(doc.changed(), Change::Appended);
    drop(doc);
    let doc2 = open(&p);
    assert_eq!(doc2.index.root.child_count, 3);
    assert_eq!(doc2.changed(), Change::Same);
    // на Windows отображённый в память файл нельзя укоротить, поэтому дальше
    // проверяем по сохранённому состоянию без открытого документа
    let stamp = doc2.stamp.clone().unwrap();
    drop(doc2);

    // перезаписали другим содержимым той же длины и больше
    std::fs::write(&p, "{\"b\":1}\n{\"b\":2}\n{\"b\":3}\n{\"b\":4}\n").unwrap();
    assert_eq!(stamp.check_path(&p), Change::Rewritten);
    // укоротили
    std::fs::write(&p, "{}\n").unwrap();
    assert_eq!(stamp.check_path(&p), Change::Rewritten);
    // удалили
    std::fs::remove_file(&p).unwrap();
    assert_eq!(stamp.check_path(&p), Change::Gone);
}

#[test]
fn end_positions_ndjson_and_array() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.ndjson");
    let mut s = String::new();
    for i in 0..2500 {
        s += &format!("{{\"n\":{i}}}\n");
    }
    std::fs::write(&p, &s).unwrap();
    let doc = open(&p);
    let pos = outline::end_positions(&doc.view());
    assert_eq!(pos, vec![2, 499]);
    let n = walk(&doc, &pos);
    assert!(label(&doc, &n).contains("2499"), "{}", label(&doc, &n));

    let p = dir.path().join("b.json");
    std::fs::write(&p, "{\"items\":[1,2,3]}").unwrap();
    let doc = open(&p);
    let pos = outline::end_positions(&doc.view());
    assert_eq!(pos, vec![0, 0]); // единственный ключ "items" — последний ребёнок корня
    let p = dir.path().join("c.json");
    std::fs::write(&p, "[10,20,30]").unwrap();
    let doc = open(&p);
    let pos = outline::end_positions(&doc.view());
    assert_eq!(pos, vec![0, 2]);
    assert!(label(&doc, &walk(&doc, &pos)).contains("30"));

    let p = dir.path().join("d.xml");
    std::fs::write(&p, "<?xml version=\"1.0\"?>\n<log><e>1</e><e>2</e><last/></log>").unwrap();
    let doc = open(&p);
    let pos = outline::end_positions(&doc.view());
    let n = walk(&doc, &pos);
    assert!(label(&doc, &n).contains("last"), "{}", label(&doc, &n));
}

#[test]
fn node_offset_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.json");
    std::fs::write(&p, "{\"users\":[{\"name\":\"a\"},{\"name\":\"b\",\"tags\":[1,2]}]}").unwrap();
    let doc = open(&p);
    let v = doc.view();
    let pos = vec![0, 0, 1, 1];
    let n = walk(&doc, &pos);
    let off = outline::node_offset(&v, &n).unwrap();
    assert_eq!(outline::reveal_positions(&v, off), pos);
    // после изменения конца (новый документ) смещение ведёт туда же
    drop(doc);
    std::fs::write(&p, "{\"users\":[{\"name\":\"a\"},{\"name\":\"b\",\"tags\":[1,2]}],\"more\":1}").unwrap();
    let doc2 = open(&p);
    assert_eq!(outline::reveal_positions(&doc2.view(), off), pos);
}

#[test]
fn archive_is_watched_not_its_copy() {
    use flate2::{write::GzEncoder, Compression};
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.json.gz");
    let gz = |text: &str| {
        let mut e = GzEncoder::new(Vec::new(), Compression::default());
        e.write_all(text.as_bytes()).unwrap();
        e.finish().unwrap()
    };
    std::fs::write(&p, gz("{\"a\":1}")).unwrap();
    let doc = open(&p);
    assert_eq!(doc.packed.as_deref(), Some("gzip"));
    assert_eq!(doc.changed(), Change::Same);
    let stamp = doc.stamp.clone().unwrap();
    drop(doc);
    std::fs::write(&p, gz("{\"a\":2,\"b\":[1,2,3]}")).unwrap();
    assert_ne!(stamp.check_path(&p), Change::Same);
}
