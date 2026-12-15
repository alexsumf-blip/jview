//! jview-core — ядро просмотрщика JSON (позже и XML) для огромных файлов.

pub mod diff;
pub mod archive;
pub mod convert;
pub mod encoding;
pub mod export;
pub mod fetch;
pub mod html;
pub mod format;
pub mod i18n;
pub mod index;
pub mod nav;
pub mod node;
pub mod outline;
pub mod query;
pub mod repair;
pub mod replace;
pub mod search;
pub mod validate;
pub mod edit;
pub mod infer;
pub mod watch;
pub mod stats;
pub mod table;
pub mod transform;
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
    /// Перевод YAML / TOML / JSON5 в JSON.
    Converting,
    /// Исправление ошибок в JSON.
    Repairing,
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
    /// Файл YAML / TOML / JSON5 с ошибкой: перевести в JSON не удалось.
    Convert(String),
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
            OpenError::Convert(e) => f.write_str(e),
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

/// Перевести текст другого формата в JSON во временный файл.
fn convert_to_temp(s: convert::Source, data: &[u8], opts: &OpenOptions, progress: &mut dyn FnMut(Phase, u64, u64) -> bool) -> Result<File, OpenError> {
    let tmp = match &opts.temp_dir {
        Some(d) => tempfile::tempfile_in(d)?,
        None => tempfile::tempfile()?,
    };
    {
        let mut w = BufWriter::with_capacity(4 << 20, &tmp);
        let ok = convert::to_json(s, data, &mut w, &mut |d, t| progress(Phase::Converting, d, t)).map_err(OpenError::Convert)?;
        if !ok {
            return Err(OpenError::Cancelled);
        }
        std::io::Write::flush(&mut w)?;
    }
    Ok(tmp)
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
    /// Файл в другом формате (YAML, TOML, JSON5), переведённый в JSON для просмотра.
    pub source: Option<convert::Source>,
    /// Ошибки, исправленные при открытии (показывается исправленный текст).
    pub repairs: Vec<repair::Fix>,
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
            // имя для определения формата: data.yaml.gz → data.yaml, в ZIP — имя файла внутри
            let hint = match kind {
                archive::Kind::Gzip => path.to_path_buf(),
                archive::Kind::Zip => PathBuf::from(packed.trim_start_matches("zip: ")),
            };
            let mut doc = Self::open_plain(tmp, path, &hint, opts, progress)?;
            doc.packed = Some(packed);
            doc.stamp = orig_stamp;
            return Ok(doc);
        }
        drop(src);
        Self::open_plain(file, path, path, opts, progress)
    }

    /// Открыть несжатый файл.
    /// `hint` — имя, по которому определяется формат (YAML, TOML, JSON5).
    fn open_plain(file: File, path: &Path, hint: &Path, opts: &OpenOptions, progress: &mut dyn FnMut(Phase, u64, u64) -> bool) -> Result<Document, OpenError> {
        let file_size = file.metadata()?.len();
        let stamp = watch::Stamp::of(&file).ok();
        let src = Storage::map(&file)?;
        let bytes = src.bytes();
        let source = convert::detect(hint, bytes);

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
            None if source.is_some() => match encoding::first_invalid_utf8(bytes, &mut |d, t| progress(Phase::Detecting, d, t)) {
                None => Detected { encoding: TextEncoding::Utf8, bom_len: 0, source: DetectSource::ValidUtf8 },
                Some(b) => encoding::guess_legacy(bytes, b),
            },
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
                        let doc = Document { storage: src, base: 0, path: path.to_path_buf(), file_size, encoding, format, index, packed: None, stamp, source: None, repairs: Vec::new() };
                        return Ok(doc.retry_as_json5(opts, progress).retry_repair(opts, progress));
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

        // YAML / TOML / JSON5 → JSON во временный файл
        let (storage, base) = match source {
            Some(s) => {
                let tmp = convert_to_temp(s, &storage.bytes()[base..], opts, progress)?;
                drop(storage);
                (Storage::map(&tmp)?, 0)
            }
            None => (storage, base),
        };
        let data = &storage.bytes()[base..];
        let index = if source.is_some() { index::build(data, &mut |d, t| progress(Phase::Indexing, d, t)) } else { build_index(data, &mut |d, t| progress(Phase::Indexing, d, t)) }
            .map_err(|_| OpenError::Cancelled)?;
        let format = if index.xml { Format::Xml } else { Format::Json };
        let doc = Document { storage, base, path: path.to_path_buf(), file_size, encoding: detected, format, index, packed: None, stamp, source, repairs: Vec::new() };
        Ok(if source.is_none() { doc.retry_as_json5(opts, progress).retry_repair(opts, progress) } else { doc })
    }

    /// JSON с ошибкой разбора, но похожий на JSON с комментариями (JSONC / JSON5):
    /// попробовать перевести; если получилось без ошибок — показать перевод.
    fn retry_as_json5(self, opts: &OpenOptions, progress: &mut dyn FnMut(Phase, u64, u64) -> bool) -> Document {
        const MAX: usize = 256 << 20;
        let Some(err) = self.index.error.as_ref().map(|e| e.offset as usize) else { return self };
        if self.index.xml || self.data().len() > MAX || !convert::looks_like_json5(self.data(), err) {
            return self;
        }
        let Ok(tmp) = convert_to_temp(convert::Source::Json5, self.data(), opts, progress) else { return self };
        let Ok(storage) = Storage::map(&tmp) else { return self };
        let Ok(index) = index::build(storage.bytes(), &mut |d, t| progress(Phase::Indexing, d, t)) else { return self };
        if index.error.is_some() || index.root.child_count == 0 {
            return self;
        }
        Document { storage, base: 0, index, format: Format::Json, source: Some(convert::Source::Json5), ..self }
    }

    /// JSON с ошибкой: попробовать исправить (запятые, скобки, кавычки,
    /// обрезанный конец…). Получилось — показать исправленный текст и список исправлений.
    fn retry_repair(self, opts: &OpenOptions, progress: &mut dyn FnMut(Phase, u64, u64) -> bool) -> Document {
        const MAX: usize = 256 << 20;
        if self.index.error.is_none() || self.index.xml || self.source.is_some() || self.data().len() > MAX {
            return self;
        }
        let Ok(Some((text, fixes))) = repair::repair(self.data(), &mut |d, t| progress(Phase::Repairing, d, t)) else { return self };
        let tmp = match &opts.temp_dir {
            Some(d) => tempfile::tempfile_in(d),
            None => tempfile::tempfile(),
        };
        let Ok(mut tmp) = tmp else { return self };
        if std::io::Write::write_all(&mut tmp, &text).is_err() {
            return self;
        }
        drop(text);
        let Ok(storage) = Storage::map(&tmp) else { return self };
        let Ok(index) = index::build(storage.bytes(), &mut |d, t| progress(Phase::Indexing, d, t)) else { return self };
        if index.error.is_some() {
            return self;
        }
        Document { storage, base: 0, index, format: Format::Json, repairs: fixes, ..self }
    }

    /// Место ошибки разбора: строка, позиция и текст вокруг.
    pub fn error_context(&self) -> Option<repair::ErrorContext> {
        let e = self.index.error.as_ref()?;
        Some(repair::context(self.data(), e.offset, 2))
    }

    /// Список исправлений для показа: не больше `max` строк.
    pub fn repairs_text(&self, max: usize) -> String {
        let mut s: String = self.repairs.iter().take(max).map(|f| format!("• {}\n", f.describe())).collect();
        if self.repairs.len() > max {
            let more = self.repairs.len() - max;
            s.push_str(&tr!("…і ще {more}\n", "…и ещё {more}\n", "…and {more} more\n"));
        }
        s
    }

    /// Название формата для строки состояния: JSON, XML, YAML, TOML, JSON5.
    pub fn format_name(&self) -> &'static str {
        match (self.source, self.index.xml) {
            (Some(s), _) => s.name(),
            (None, true) => "XML",
            (None, false) => "JSON",
        }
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
