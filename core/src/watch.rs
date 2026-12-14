//! Слежение за файлом: изменился ли он на диске и как (дописан в конец или
//! перезаписан). Сам документ при изменении открывается заново — индексация
//! быстрая, а так не нужно поддерживать «дописываемый» индекс.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

/// Сколько последних байтов файла запоминаем, чтобы отличить дописывание от перезаписи.
const TAIL: u64 = 256;

/// Состояние файла в момент открытия.
#[derive(Clone, Debug)]
pub struct Stamp {
    pub size: u64,
    pub modified: Option<SystemTime>,
    tail: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Не менялся.
    Same,
    /// Старое содержимое на месте, в конец дописаны данные (лог, NDJSON).
    Appended,
    /// Файл перезаписан или укорочен.
    Rewritten,
    /// Файл удалён или недоступен.
    Gone,
}

fn read_tail(mut f: &File, size: u64) -> std::io::Result<Vec<u8>> {
    let n = size.min(TAIL);
    f.seek(SeekFrom::Start(size - n))?;
    let mut buf = vec![0; n as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

impl Stamp {
    pub fn of(f: &File) -> std::io::Result<Stamp> {
        let meta = f.metadata()?;
        let size = meta.len();
        Ok(Stamp { size, modified: meta.modified().ok(), tail: read_tail(f, size)? })
    }

    /// Сравнить с текущим состоянием открытого файла.
    pub fn check(&self, f: &File) -> Change {
        let Ok(meta) = f.metadata() else { return Change::Gone };
        let size = meta.len();
        let modified = meta.modified().ok();
        if size == self.size && modified == self.modified {
            return Change::Same;
        }
        if size < self.size {
            return Change::Rewritten;
        }
        // хвост старого содержимого должен остаться на своём месте
        match read_tail(f, self.size) {
            Ok(t) if t == self.tail && size > self.size => Change::Appended,
            Ok(_) => Change::Rewritten,
            Err(_) => Change::Gone,
        }
    }

    /// То же по пути (файл открывается заново на время проверки).
    pub fn check_path(&self, path: &Path) -> Change {
        match File::open(path) {
            Ok(f) => self.check(&f),
            Err(_) => Change::Gone,
        }
    }
}
