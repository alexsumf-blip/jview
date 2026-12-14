//! Открытие .gz и .zip.
use flate2::write::{DeflateEncoder, GzEncoder};
use flate2::Compression;
use jview_core::*;
use std::io::Write;

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// Простой ZIP: (имя, данные, сжимать?).
fn zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, deflate) in files {
        let body = if *deflate {
            let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        } else {
            data.to_vec()
        };
        let method: u16 = if *deflate { 8 } else { 0 };
        let off = out.len() as u32;
        let crc = crc32(data);
        let mut h = Vec::new();
        h.extend_from_slice(b"PK\x03\x04");
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(&0x800u16.to_le_bytes());
        h.extend_from_slice(&method.to_le_bytes());
        h.extend_from_slice(&[0, 0, 0, 0]);
        h.extend_from_slice(&crc.to_le_bytes());
        h.extend_from_slice(&(body.len() as u32).to_le_bytes());
        h.extend_from_slice(&(data.len() as u32).to_le_bytes());
        h.extend_from_slice(&(name.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(&body);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x800u16.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(body.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn open(bytes: &[u8], entry: Option<&str>) -> Result<Document, OpenError> {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(bytes).unwrap();
    let opts = OpenOptions { zip_entry: entry.map(String::from), ..Default::default() };
    Document::open(f.path(), &opts, &mut |_, _, _| true)
}

fn first_label(d: &Document) -> String {
    let v = d.view();
    let top = outline::top_level(&v);
    outline::label(&v, &top[0])
}

#[test]
fn gzip_json_and_multimember() {
    let json = "{\"a\": [1, 2, 3], \"t\": \"Привіт\"}".as_bytes();
    let d = open(&gz(json), None).unwrap();
    assert_eq!(d.packed.as_deref(), Some("gzip"));
    assert_eq!(d.data(), json);
    assert_eq!(first_label(&d), "{2}");
    // два gzip подряд (так часто дописывают логи)
    let mut two = gz(b"{\"n\":1}\n");
    two.extend(gz(b"{\"n\":2}\n"));
    let d = open(&two, None).unwrap();
    assert!(d.is_multi_root());
    assert_eq!(d.index.root.child_count, 2);
}

#[test]
fn gzip_in_legacy_encoding_and_cancel() {
    let (cp, _, _) = encoding_rs::WINDOWS_1251.encode("{\"имя\": \"Привет, мир\"}");
    let d = open(&gz(&cp), Some("ignored")).unwrap();
    assert_eq!(d.encoding.encoding.name(), "windows-1251");
    assert!(String::from_utf8_lossy(d.data()).contains("Привет"));
    let big: Vec<u8> = (0..3_000_000).flat_map(|i: u32| format!("{{\"i\":{i}}}\n").into_bytes()).collect();
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(&gz(&big)).unwrap();
    let r = Document::open(f.path(), &OpenOptions::default(), &mut |p, _, _| p != Phase::Unpacking);
    assert!(matches!(r, Err(OpenError::Cancelled)));
}

#[test]
fn zip_single_multiple_and_stored() {
    let z = zip(&[("readme.md", b"hello", false), ("data/users.json", b"[{\"id\": 7}]", true)]);
    let d = open(&z, None).unwrap();
    assert_eq!(d.packed.as_deref(), Some("zip: data/users.json"));
    assert_eq!(first_label(&d), "[1]");

    let z = zip(&[("a.json", b"{\"x\": 1}", true), ("b.xml", b"<r><i/></r>", false), ("dir/", b"", false)]);
    match open(&z, None) {
        Err(OpenError::ChooseEntry(list)) => assert_eq!(list, ["a.json", "b.xml"]),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("должен попросить выбрать"),
    }
    let d = open(&z, Some("b.xml")).unwrap();
    assert!(d.index.xml);
    assert_eq!(d.packed.as_deref(), Some("zip: b.xml"));

    // единственный файл с непривычным расширением
    let z = zip(&[("export.dat", b"[1,2]", true)]);
    assert_eq!(first_label(&open(&z, None).unwrap()), "[2]");
}

#[test]
fn damaged_archives_are_errors() {
    let z = zip(&[("a.json", b"{\"x\": 1}", true)]);
    let cut = &z[..z.len() - 30];
    assert!(open(cut, None).is_err());
    let mut g = gz(b"{\"x\": [1,2,3,4,5,6,7,8,9]}");
    let n = g.len();
    g.truncate(n - 12);
    // обрезанный gzip: что успели распаковать — показываем или сообщаем об ошибке, но не падаем
    let _ = open(&g, None);
}
