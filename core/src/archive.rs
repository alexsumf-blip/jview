//! Сжатые файлы: `.gz` и `.zip` открываются без ручной распаковки.
//!
//! Распаковка идёт потоком во временный файл (как перекодирование), дальше
//! он отображается в память и индексируется обычным образом.
//! ZIP читается своим маленьким разборщиком (хранение и Deflate, ZIP64).

use flate2::read::{DeflateDecoder, MultiGzDecoder};
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gzip,
    Zip,
}

/// Сжат ли файл (по первым байтам).
pub fn detect(head: &[u8]) -> Option<Kind> {
    if head.starts_with(&[0x1f, 0x8b]) {
        Some(Kind::Gzip)
    } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Some(Kind::Zip)
    } else {
        None
    }
}

/// Файл внутри ZIP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub compressed: u64,
    pub size: u64,
    /// Смещение локального заголовка.
    header: u64,
}

impl Entry {
    /// Похоже на JSON / XML по расширению.
    pub fn is_data(&self) -> bool {
        let n = self.name.to_ascii_lowercase();
        [".json", ".jsonl", ".ndjson", ".geojson", ".xml", ".txt", ".log"].iter().any(|e| n.ends_with(e))
    }

    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn u64le(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

fn bad(msg: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, msg)
}

fn damaged() -> std::io::Error {
    bad(crate::tr!("пошкоджений ZIP-архів", "повреждённый ZIP-архив", "damaged ZIP archive"))
}

/// Список файлов ZIP по центральному каталогу.
pub fn zip_entries(data: &[u8]) -> std::io::Result<Vec<Entry>> {
    // конец центрального каталога: с конца, комментарий до 64 КБ
    let n = data.len();
    if n < 22 {
        return Err(damaged());
    }
    let from = n.saturating_sub(22 + 65535);
    let eocd = (from..=n - 22).rev().find(|&i| data[i..].starts_with(b"PK\x05\x06")).ok_or_else(damaged)?;
    let mut count = u16le(data, eocd + 10) as u64;
    let mut cd_off = u32le(data, eocd + 16) as u64;
    // ZIP64: локатор прямо перед концом каталога
    if eocd >= 20 && data[eocd - 20..].starts_with(b"PK\x06\x07") {
        let z64 = u64le(data, eocd - 20 + 8) as usize;
        if z64 + 56 <= n && data[z64..].starts_with(b"PK\x06\x06") {
            count = u64le(data, z64 + 32);
            cd_off = u64le(data, z64 + 48);
        }
    }
    let mut out = Vec::new();
    let mut p = cd_off as usize;
    for _ in 0..count {
        if p + 46 > n || !data[p..].starts_with(b"PK\x01\x02") {
            return Err(damaged());
        }
        let flags = u16le(data, p + 8);
        let method = u16le(data, p + 10);
        let mut compressed = u32le(data, p + 20) as u64;
        let mut size = u32le(data, p + 24) as u64;
        let name_len = u16le(data, p + 28) as usize;
        let extra_len = u16le(data, p + 30) as usize;
        let comment_len = u16le(data, p + 32) as usize;
        let mut header = u32le(data, p + 42) as u64;
        if p + 46 + name_len + extra_len > n {
            return Err(damaged());
        }
        let raw_name = &data[p + 46..p + 46 + name_len];
        // бит 11 — имя в UTF-8, иначе CP437 (для латиницы совпадает)
        let name = if flags & 0x800 != 0 { String::from_utf8_lossy(raw_name).into_owned() } else { raw_name.iter().map(|&b| if b < 0x80 { b as char } else { '?' }).collect() };
        // ZIP64: настоящие размеры в дополнительном поле 0x0001
        let mut e = p + 46 + name_len;
        let end = e + extra_len;
        while e + 4 <= end {
            let id = u16le(data, e);
            let len = u16le(data, e + 2) as usize;
            if id == 1 {
                let mut q = e + 4;
                if size == 0xFFFF_FFFF && q + 8 <= e + 4 + len {
                    size = u64le(data, q);
                    q += 8;
                }
                if compressed == 0xFFFF_FFFF && q + 8 <= e + 4 + len {
                    compressed = u64le(data, q);
                    q += 8;
                }
                if header == 0xFFFF_FFFF && q + 8 <= e + 4 + len {
                    header = u64le(data, q);
                }
            }
            e += 4 + len;
        }
        out.push(Entry { name, method, compressed, size, header });
        p += 46 + name_len + extra_len + comment_len;
    }
    Ok(out)
}

/// Какой файл из ZIP открыть: заданный по имени; иначе единственный JSON/XML
/// (или единственный файл вообще). Err(список) — надо выбрать.
pub fn pick_entry(entries: &[Entry], wanted: Option<&str>) -> Result<Entry, Vec<String>> {
    if let Some(w) = wanted {
        if let Some(e) = entries.iter().find(|e| e.name == w) {
            return Ok(e.clone());
        }
    }
    let files: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir()).collect();
    let data: Vec<&Entry> = files.iter().copied().filter(|e| e.is_data()).collect();
    match (data.len(), files.len()) {
        (1, _) => Ok(data[0].clone()),
        (0, 1) => Ok(files[0].clone()),
        (0, _) => Err(files.iter().map(|e| e.name.clone()).collect()),
        _ => Err(data.iter().map(|e| e.name.clone()).collect()),
    }
}

/// Счётчик прочитанных сжатых байт (для прогресса).
struct Counting<'a> {
    inner: &'a [u8],
    pos: usize,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.inner.len() - self.pos);
        buf[..n].copy_from_slice(&self.inner[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Распаковать поток в `w`. Ok(false) — отменено.
fn pump(r: &mut dyn Read, w: &mut dyn Write, pos: &dyn Fn() -> u64, total: u64, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    let mut buf = vec![0u8; 1 << 20];
    let mut next = 0u64;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(true);
        }
        w.write_all(&buf[..n])?;
        let p = pos();
        if p >= next {
            next = p + (8 << 20);
            if !progress(p.min(total), total) {
                return Ok(false);
            }
        }
    }
}

/// Распаковать `.gz` (в том числе из нескольких частей). Ok(false) — отменено.
pub fn gunzip(data: &[u8], w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    let counter = std::cell::Cell::new(0u64);
    struct Track<'a, 'b> {
        c: Counting<'a>,
        at: &'b std::cell::Cell<u64>,
    }
    impl Read for Track<'_, '_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.c.read(buf)?;
            self.at.set(self.c.pos as u64);
            Ok(n)
        }
    }
    let src = Track { c: Counting { inner: data, pos: 0 }, at: &counter };
    let mut dec = MultiGzDecoder::new(std::io::BufReader::with_capacity(1 << 20, src));
    pump(&mut dec, w, &|| counter.get(), data.len() as u64, progress)
}

/// Распаковать файл из ZIP. Ok(false) — отменено.
pub fn unzip(data: &[u8], e: &Entry, w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    let h = e.header as usize;
    if h + 30 > data.len() || !data[h..].starts_with(b"PK\x03\x04") {
        return Err(damaged());
    }
    if u16le(data, h + 6) & 1 != 0 {
        return Err(bad(crate::tr!("файл в архіві зашифровано", "файл в архиве зашифрован", "the file in the archive is encrypted")));
    }
    let start = h + 30 + u16le(data, h + 26) as usize + u16le(data, h + 28) as usize;
    let end = start.checked_add(e.compressed as usize).filter(|&x| x <= data.len()).ok_or_else(damaged)?;
    let body = &data[start..end];
    match e.method {
        0 => {
            for (k, chunk) in body.chunks(8 << 20).enumerate() {
                w.write_all(chunk)?;
                if !progress((k * (8 << 20) + chunk.len()) as u64, body.len() as u64) {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        8 => {
            let counter = std::cell::Cell::new(0u64);
            struct Track<'a, 'b> {
                c: Counting<'a>,
                at: &'b std::cell::Cell<u64>,
            }
            impl Read for Track<'_, '_> {
                fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                    let n = self.c.read(buf)?;
                    self.at.set(self.c.pos as u64);
                    Ok(n)
                }
            }
            let src = Track { c: Counting { inner: body, pos: 0 }, at: &counter };
            let mut dec = DeflateDecoder::new(std::io::BufReader::with_capacity(1 << 20, src));
            pump(&mut dec, w, &|| counter.get(), body.len() as u64, progress)
        }
        m => Err(bad(crate::tr!(
            "непідтримуваний метод стиснення в ZIP ({m}); підтримуються Deflate і без стиснення",
            "неподдерживаемый метод сжатия в ZIP ({m}); поддерживаются Deflate и без сжатия",
            "unsupported ZIP compression method ({m}); Deflate and stored are supported"
        ))),
    }
}
