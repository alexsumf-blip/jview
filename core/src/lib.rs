//! jview-core — ядро просмотрщика JSON (позже и XML) для огромных файлов.

pub mod diff;
pub mod archive;
pub mod encoding;
pub mod export;
pub mod format;
pub mod i18n;
pub mod index;
pub mod nav;
pub mod node;
pub mod outline;
pub mod query;
pub mod replace;
pub mod search;
pub mod validate;
pub mod edit;
pub mod infer;
pub mod watch;
pub mod stats;
pub mod table;
pub mod xml;
pub mod xsd;

use encoding::{DetectSource, Detected, TextEncoding};
use memmap2::Mmap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub use index::{CKind, Index, ParseError};

/// Версия программы: в релизе — из метки (переменная JVIEW_VERSION при сборке),
/// иначе — из Cargo.toml с пометкой «-dev».
pub fn version() -> &'static str {
    match option_env!("JVIEW_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => concat!(env!("CARGO_PKG_VERSION"), "-dev"),
    }
}
pub use node::{Child, ContainerInfo, HitPlace, Location, Span, ValueKind, View};
pub use search::{Hit, Scope, SearchEnd, SearchOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Распаковка .gz / .zip во временный файл.
    Unpacking,
    /// Проверка/определение кодировки.
    Detecting,
    /// Перекодирование во временный UTF-8 файл.
    Decoding,
    /// Построение индекса.
    Indexing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Xml,
}

#[derive(Default, Clone)]
pub struct OpenOptions {
    /// Принудительная кодировка (имя, например "windows-1251").
    pub encoding: Option<String>,
    /// Куда писать временный файл при перекодировании и распаковке (на Android — cacheDir).
    pub temp_dir: Option<PathBuf>,
    /// Какой файл открыть из ZIP-архива (если в нём несколько JSON/XML).
    pub zip_entry: Option<String>,
}

#[derive(Debug)]
pub enum OpenError {
    Io(std::io::Error),
    UnknownEncoding(String),
    /// Не обычный файл (канал/поток): размер неизвестен, отобразить в память нельзя.
    NotAFile,
    Cancelled,
    /// В ZIP-архиве несколько подходящих файлов — надо выбрать (`OpenOptions::zip_entry`).
    ChooseEntry(Vec<String>),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(e) => f.write_str(&crate::tr!("помилка читання файлу: {e}", "ошибка чтения файла: {e}", "file read error: {e}")),
            OpenError::UnknownEncoding(s) => f.write_str(&crate::tr!("невідоме кодування: {s}", "неизвестная кодировка: {s}", "unknown encoding: {s}")),
            OpenError::NotAFile => f.write_str(&crate::tr!(
                "це потік даних, а не файл — спочатку збережіть його у файл",
                "это поток данных, а не файл — сначала сохраните его в файл",
                "this is a data stream, not a file — save it to a file first"
            )),
            OpenError::Cancelled => f.write_str(&crate::tr!("скасовано", "отменено", "cancelled")),
            OpenError::ChooseEntry(list) => {
                let n = list.len();
                f.write_str(&crate::tr!("в архіві {n} файлів — виберіть один", "в архиве {n} файлов — выберите один", "the archive has {n} files — choose one"))
            }
        }
    }
}

impl std::error::Error for OpenError {}

impl From<std::io::Error> for OpenError {
    fn from(e: std::io::Error) -> Self {
        OpenError::Io(e)
    }
}

/// XML, если первый непробельный символ — '<'.
pub fn looks_like_xml(data: &[u8]) -> bool {
    data.iter().take(1 << 16).find(|b| !index::is_ws(**b)) == Some(&b'<')
}

/// Индекс JSON или XML — по содержимому.
pub fn build_index(data: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Index, index::Cancelled> {
    if looks_like_xml(data) { xml::build(data, progress) } else { index::build(data, progress) }
}

enum Storage {
    Map(Mmap),
    Empty,
}

impl Storage {
    fn bytes(&self) -> &[u8] {
        match self {
            Storage::Map(m) => m,
            Storage::Empty => &[],
        }
    }

    fn map(f: &File) -> std::io::Result<Storage> {
        if f.metadata()?.len() == 0 {
            return Ok(Storage::Empty);
        }
        // SAFETY: файл открыт только на чтение; если его изменят снаружи во
        // время просмотра, мы покажем «мусор», но память не испортим.
        Ok(Storage::Map(unsafe { Mmap::map(f)? }))
    }
}

pub struct Document {
    storage: Storage,
    base: usize,
    pub path: PathBuf,
    pub file_size: u64,
    pub encoding: Detected,
    pub format: Format,
    pub index: Index,
    /// Состояние исходного файла при открытии (для слежения за изменениями).
    pub stamp: Option<watch::Stamp>,
    /// Откуда распакован: "gzip" или "zip: имя/в/архиве".
    pub packed: Option<String>,
}

impl Document {
    /// Открывает и индексирует файл. `progress(фаза, сделано, всего)` -> false = отмена.
    pub fn open(
        path: &Path,
        opts: &OpenOptions,
        progress: &mut dyn FnMut(Phase, u64, u64) -> bool,
    ) -> Result<Document, OpenError> {
        let file = File::open(path)?;
        Self::open_file(file, path, opts, progress)
    }

    /// То же, но для уже открытого файла (на Android — дескриптор из ContentResolver).
    /// `path` нужен только для отображения.
    pub fn open_file(
        file: File,
        path: &Path,
        opts: &OpenOptions,
        progress: &mut dyn FnMut(Phase, u64, u64) -> bool,
    ) -> Result<Document, OpenError> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(OpenError::NotAFile);
        }
        let src = Storage::map(&file)?;
        // .gz / .zip: распаковать во временный файл и открыть его
        if let Some(kind) = archive::detect(&src.bytes()[..src.bytes().len().min(4)]) {
            // слежение — за самим архивом, а не за распакованной копией
            let orig_stamp = watch::Stamp::of(&file).ok();
            let tmp = match &opts.temp_dir {
                Some(d) => tempfile::tempfile_in(d)?,
                None => tempfile::tempfile()?,
            };
            let packed;
            {
                let mut w = BufWriter::with_capacity(4 << 20, &tmp);
                let mut p = |d, t| progress(Phase::Unpacking, d, t);
                let ok = match kind {
                    archive::Kind::Gzip => {
                        packed = "gzip".to_string();
                        archive::gunzip(src.bytes(), &mut w, &mut p)?
                    }
                    archive::Kind::Zip => {
                        let entries = archive::zip_entries(src.bytes())?;
                        let e = archive::pick_entry(&entries, opts.zip_entry.as_deref()).map_err(OpenError::ChooseEntry)?;
                        packed = format!("zip: {}", e.name);
                        archive::unzip(src.bytes(), &e, &mut w, &mut p)?
                    }
                };
                if !ok {
                    return Err(OpenError::Cancelled);
                }
                std::io::Write::flush(&mut w)?;
            }
            drop(src);
            let mut doc = Self::open_plain(tmp, path, opts, progress)?;
            doc.packed = Some(packed);
            doc.stamp = orig_stamp;
            return Ok(doc);
        }
        drop(src);
        Self::open_plain(file, path, opts, progress)
    }

    /// Открыть несжатый файл.
    fn open_plain(file: File, path: &Path, opts: &OpenOptions, progress: &mut dyn FnMut(Phase, u64, u64) -> bool) -> Result<Document, OpenError> {
        let file_size = file.metadata()?.len();
        let stamp = watch::Stamp::of(&file).ok();
        let src = Storage::map(&file)?;
        let bytes = src.bytes();

        let quick = match &opts.encoding {
            Some(label) => {
                let enc = TextEncoding::from_label(label).ok_or_else(|| OpenError::UnknownEncoding(label.clone()))?;
                // BOM всё равно пропускаем, если он совпадает с выбранной кодировкой
                let bom_len = match encoding::detect_quick(&bytes[..bytes.len().min(4)]) {
                    Some(a) if a.source == DetectSource::Bom && a.encoding == enc => a.bom_len,
                    _ => 0,
                };
                Some(Detected { encoding: enc, bom_len, source: DetectSource::Override })
            }
            None => encoding::detect_quick(bytes),
        };

        let detected = match quick {
            Some(d) => d,
            None => {
                // Признаков нет: проверяем UTF-8 в отдельном потоке и одновременно
                // индексируем, предполагая UTF-8 (так бывает почти всегда).
                use std::sync::atomic::{AtomicBool, Ordering};
                let stop = AtomicBool::new(false);
                let (bad, idx) = std::thread::scope(|s| {
                    let h = s.spawn(|| encoding::first_invalid_utf8(bytes, &mut |_, _| !stop.load(Ordering::Relaxed)));
                    let r = build_index(bytes, &mut |d, t| progress(Phase::Indexing, d, t));
                    if r.is_err() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    let idx = Some(r);
                    (h.join().unwrap(), idx)
                });
                match (bad, idx) {
                    (_, Some(Err(_))) => return Err(OpenError::Cancelled),
                    (None, Some(Ok(index))) => {
                        let encoding = Detected { encoding: TextEncoding::Utf8, bom_len: 0, source: DetectSource::ValidUtf8 };
                        let format = if index.xml { Format::Xml } else { Format::Json };
                        return Ok(Document { storage: src, base: 0, path: path.to_path_buf(), file_size, encoding, format, index, packed: None, stamp });
                    }
                    (None, None) => unreachable!(),
                    (Some(b), _) => encoding::guess_legacy(bytes, b),
                }
            }
        };

        let (storage, base) = if detected.encoding.needs_transcode() {
            let tmp = match &opts.temp_dir {
                Some(d) => tempfile::tempfile_in(d)?,
                None => tempfile::tempfile()?,
            };
            {
                let mut w = BufWriter::with_capacity(4 << 20, &tmp);
                let ok = encoding::transcode_to_utf8(&bytes[detected.bom_len..], detected.encoding, &mut w, &mut |d, t| {
                    progress(Phase::Decoding, d, t)
                })?;
                if !ok {
                    return Err(OpenError::Cancelled);
                }
                std::io::Write::flush(&mut w)?;
            }
            drop(src);
            (Storage::map(&tmp)?, 0)
        } else {
            (src, detected.bom_len)
        };

        let data = &storage.bytes()[base..];
        let index = build_index(data, &mut |d, t| progress(Phase::Indexing, d, t)).map_err(|_| OpenError::Cancelled)?;
        let format = if index.xml { Format::Xml } else { Format::Json };
        Ok(Document { storage, base, path: path.to_path_buf(), file_size, encoding: detected, format, index, packed: None, stamp })
    }

    /// Текст документа в UTF-8 (без BOM).
    pub fn data(&self) -> &[u8] {
        &self.storage.bytes()[self.base..]
    }

    /// Байты файла перед текстом (BOM). Для правки на месте.
    pub fn head(&self) -> &[u8] {
        &self.storage.bytes()[..self.base]
    }

    pub fn view(&self) -> View<'_> {
        View { data: self.data(), idx: &self.index }
    }

    /// Изменился ли файл на диске с момента открытия.
    pub fn changed(&self) -> watch::Change {
        match &self.stamp {
            Some(s) => s.check_path(&self.path),
            None => watch::Change::Same,
        }
    }

    /// true, если в файле несколько значений верхнего уровня (NDJSON / JSON Lines).
    pub fn is_multi_root(&self) -> bool {
        !self.index.xml && self.index.root.child_count > 1
    }
}
