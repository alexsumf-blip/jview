//! Навигация: история переходов (назад/вперёд) и закладки на узлах.
//!
//! Узел запоминается смещением начала его значения в документе: по нему
//! дерево раскрывается до узла (`outline::reveal_positions`). Вместе со
//! смещением хранится путь (`$.users[5].name`) — по нему закладка проверяется,
//! если файл изменился.

use crate::node::View;
use crate::outline::Node;

/// Смещение, по которому узел можно найти снова (для значения — начало значения;
/// для диапазона — начало первого элемента).
pub fn node_offset(v: &View, n: &Node) -> Option<u64> {
    match n {
        Node::Value { child, .. } => Some(child.value.start),
        Node::Group { container, from, .. } => v.children(container, *from, 1).pop().map(|c| c.value.start),
    }
}

/// Путь узла, начинающегося в `off`.
pub fn path_at(v: &View, off: u64) -> String {
    v.path_string(&v.locate(off).path)
}

/// История переходов, как в браузере.
#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<u64>,
    pos: usize,
}

const HISTORY_MAX: usize = 200;

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pos = 0;
    }

    pub fn current(&self) -> Option<u64> {
        self.entries.get(self.pos).copied()
    }

    /// Новый переход: всё «вперёд» отбрасывается. Повтор текущего узла не записывается.
    pub fn visit(&mut self, off: u64) {
        if self.current() == Some(off) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.pos + 1);
        }
        self.entries.push(off);
        if self.entries.len() > HISTORY_MAX {
            self.entries.remove(0);
        }
        self.pos = self.entries.len() - 1;
    }

    pub fn can_back(&self) -> bool {
        self.pos > 0
    }

    pub fn can_forward(&self) -> bool {
        self.pos + 1 < self.entries.len()
    }

    pub fn back(&mut self) -> Option<u64> {
        if !self.can_back() {
            return None;
        }
        self.pos -= 1;
        self.current()
    }

    pub fn forward(&mut self) -> Option<u64> {
        if !self.can_forward() {
            return None;
        }
        self.pos += 1;
        self.current()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub offset: u64,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileMarks {
    key: String,
    size: u64,
    marks: Vec<Bookmark>,
}

/// Закладки всех файлов. Файл определяется ключом (путь или адрес) и размером:
/// если размер изменился, смещения могли уехать — закладки проверяются по пути.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bookmarks {
    files: Vec<FileMarks>,
}

/// Сколько файлов с закладками помнить (самые давние забываются).
const FILES_MAX: usize = 100;
/// Закладок на файл.
pub const MARKS_MAX: usize = 100;

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Bookmarks {
    /// Разобрать сохранённый текст. Строки: `F<TAB>размер<TAB>ключ`, затем `B<TAB>смещение<TAB>путь`.
    pub fn parse(text: &str) -> Bookmarks {
        let mut files: Vec<FileMarks> = Vec::new();
        for line in text.lines() {
            let mut it = line.splitn(3, '\t');
            match (it.next(), it.next(), it.next()) {
                (Some("F"), Some(size), Some(key)) => {
                    if let Ok(size) = size.parse() {
                        files.push(FileMarks { key: key.to_string(), size, marks: Vec::new() });
                    }
                }
                (Some("B"), Some(off), Some(path)) => {
                    if let (Some(f), Ok(offset)) = (files.last_mut(), off.parse()) {
                        f.marks.push(Bookmark { offset, path: path.to_string() });
                    }
                }
                _ => {}
            }
        }
        files.retain(|f| !f.marks.is_empty());
        Bookmarks { files }
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        for f in &self.files {
            out.push_str(&format!("F\t{}\t{}\n", f.size, clean(&f.key)));
            for m in &f.marks {
                out.push_str(&format!("B\t{}\t{}\n", m.offset, clean(&m.path)));
            }
        }
        out
    }

    fn find(&self, key: &str) -> Option<usize> {
        self.files.iter().position(|f| f.key == key)
    }

    /// Закладки файла (в порядке добавления).
    pub fn list(&self, key: &str) -> &[Bookmark] {
        self.find(key).map_or(&[], |i| &self.files[i].marks)
    }

    pub fn contains(&self, key: &str, offset: u64) -> bool {
        self.list(key).iter().any(|m| m.offset == offset)
    }

    /// Добавить закладку, а если она уже есть — убрать. Возвращает true, если добавлена.
    pub fn toggle(&mut self, key: &str, size: u64, offset: u64, path: &str) -> bool {
        let i = match self.find(key) {
            Some(i) => i,
            None => {
                self.files.push(FileMarks { key: key.to_string(), size, marks: Vec::new() });
                self.files.len() - 1
            }
        };
        let f = &mut self.files[i];
        f.size = size;
        let added = if let Some(k) = f.marks.iter().position(|m| m.offset == offset) {
            f.marks.remove(k);
            false
        } else {
            f.marks.push(Bookmark { offset, path: path.to_string() });
            if f.marks.len() > MARKS_MAX {
                f.marks.remove(0);
            }
            true
        };
        // последний изменённый файл — в конец, старые забываются первыми
        let f = self.files.remove(i);
        if !f.marks.is_empty() {
            self.files.push(f);
        }
        if self.files.len() > FILES_MAX {
            self.files.remove(0);
        }
        added
    }

    pub fn remove(&mut self, key: &str, offset: u64) {
        if self.contains(key, offset) {
            self.toggle(key, 0, offset, "");
        }
    }

    pub fn clear_file(&mut self, key: &str) {
        self.files.retain(|f| f.key != key);
    }

    /// Проверить закладки открытого файла: если файл изменился, оставить только те,
    /// у которых по смещению тот же путь. Возвращает число удалённых.
    pub fn validate(&mut self, key: &str, size: u64, v: &View) -> usize {
        let Some(i) = self.find(key) else { return 0 };
        let f = &mut self.files[i];
        if f.size == size {
            return 0;
        }
        let before = f.marks.len();
        let lim = v.idx.limit;
        f.marks.retain(|m| m.offset < lim && path_at(v, m.offset) == m.path);
        f.size = size;
        let removed = before - f.marks.len();
        if f.marks.is_empty() {
            self.files.remove(i);
        }
        removed
    }
}
