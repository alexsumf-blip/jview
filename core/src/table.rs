//! Табличный вид: массив однотипных объектов (или строки NDJSON, или
//! повторяющиеся элементы XML) как таблица, и выгрузка в CSV.
//!
//! Колонки собираются по первым строкам: ключи объектов (вложенные объекты
//! раскрываются на один уровень: `address.city`), для XML — атрибуты (`@id`)
//! и дочерние элементы. Строки читаются лениво, по номеру.

use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::outline::Node;
use crate::{tr, CKind};
use std::collections::HashMap;
use std::io::Write;

/// Сколько строк смотреть, чтобы собрать колонки.
const SAMPLE_ROWS: usize = 1000;
const MAX_COLUMNS: usize = 300;
/// Вложенный объект раскрывается в колонки, если в нём не больше стольких ключей.
const FLATTEN_MAX_KEYS: usize = 30;
const BATCH: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// Заголовок: "id", "address.city", "@id", "title"; "#" — номер/ключ строки, "value" — само значение.
    pub name: String,
    kind: ColKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ColKind {
    /// Номер элемента массива или ключ (для объекта-словаря).
    RowKey,
    /// Само значение строки (если это не объект).
    Value,
    /// Путь по ключам внутри объекта.
    Keys(Vec<String>),
    /// XML: атрибут.
    Attr(String),
    /// XML: дочерний элемент (текст первого с таким именем).
    Elem(String),
}

#[derive(Clone, Debug)]
pub struct Table {
    pub container: ContainerInfo,
    /// Строки — дети контейнера с номерами [from, to).
    pub from: u64,
    pub to: u64,
    pub columns: Vec<Column>,
    xml: bool,
}

fn is_container(k: ValueKind) -> bool {
    matches!(k, ValueKind::Object | ValueKind::Array | ValueKind::Element)
}

/// Дети объекта: ключ → значение.
fn object_map(v: &View, obj: &Child) -> HashMap<String, Child> {
    let c = v.container(obj.value.start);
    v.children(&c, 0, usize::MAX).into_iter().filter_map(|k| v.key_text(&k).map(|t| (t, k))).collect()
}

/// Число атрибутов в начале элемента XML (с них начинаются его дети).
fn attr_count(v: &View, c: &ContainerInfo) -> u64 {
    if c.kind != CKind::Element {
        return 0;
    }
    let mut n = 0;
    loop {
        let kids = v.children(c, n, 64);
        let a = kids.iter().take_while(|k| k.kind == ValueKind::Attribute).count() as u64;
        n += a;
        if a < kids.len() as u64 || kids.len() < 64 {
            return n;
        }
    }
}

impl Table {
    /// Таблица для узла дерева: массив, словарь объектов, диапазон, элемент XML.
    /// Для строки NDJSON (значения верхнего уровня) — таблица всего документа.
    pub fn for_node(v: &View, n: &Node) -> Option<Table> {
        let (c, from, to) = match n {
            Node::Group { container, from, to } => (*container, *from, *to),
            Node::Value { child, .. } => {
                if !is_container(child.kind) {
                    return Self::for_document(v);
                }
                let c = v.container(child.value.start);
                // объект с не-объектами внутри (обычная запись) — таблица строк документа NDJSON
                if child.kind == ValueKind::Object {
                    let kids = v.children(&c, 0, 50);
                    let objs = kids.iter().filter(|k| k.kind == ValueKind::Object).count();
                    if kids.is_empty() || objs * 2 < kids.len() {
                        return Self::for_document(v);
                    }
                }
                let a = attr_count(v, &c);
                (c, a, c.child_count)
            }
        };
        if from >= to {
            return None;
        }
        Some(Self::build(v, c, from, to))
    }

    /// Таблица из значений верхнего уровня (NDJSON), если их больше одного.
    pub fn for_document(v: &View) -> Option<Table> {
        let r = v.root();
        if v.idx.xml || r.child_count < 2 {
            return None;
        }
        Some(Self::build(v, r, 0, r.child_count))
    }

    fn build(v: &View, c: ContainerInfo, from: u64, to: u64) -> Table {
        let xml = v.idx.xml;
        let mut cols: Vec<Column> = vec![Column { name: "#".into(), kind: ColKind::RowKey }];
        let mut seen: std::collections::HashSet<ColKind> = std::collections::HashSet::new();
        let mut has_value = false;
        let mut push = |cols: &mut Vec<Column>, name: String, kind: ColKind| {
            if cols.len() < MAX_COLUMNS && seen.insert(kind.clone()) {
                cols.push(Column { name, kind });
            }
        };
        let sample = v.children(&c, from, ((to - from) as usize).min(SAMPLE_ROWS));
        for row in &sample {
            if xml {
                if row.kind != ValueKind::Element {
                    has_value = true;
                    continue;
                }
                let rc = v.container(row.value.start);
                for k in v.children(&rc, 0, 500) {
                    match k.kind {
                        ValueKind::Attribute => {
                            let n = v.key_text(&k).unwrap_or_default();
                            push(&mut cols, format!("@{n}"), ColKind::Attr(n));
                        }
                        ValueKind::Element => {
                            let n = v.key_text(&k).unwrap_or_default();
                            push(&mut cols, n.clone(), ColKind::Elem(n));
                        }
                        ValueKind::Text | ValueKind::CData => has_value = true,
                        _ => {}
                    }
                }
                continue;
            }
            if row.kind != ValueKind::Object {
                has_value = true;
                continue;
            }
            let rc = v.container(row.value.start);
            for k in v.children(&rc, 0, MAX_COLUMNS) {
                let Some(name) = v.key_text(&k) else { continue };
                let small_obj = k.kind == ValueKind::Object && v.container(k.value.start).child_count as usize <= FLATTEN_MAX_KEYS;
                if small_obj {
                    let kc = v.container(k.value.start);
                    let inner = v.children(&kc, 0, FLATTEN_MAX_KEYS);
                    if inner.is_empty() {
                        push(&mut cols, name.clone(), ColKind::Keys(vec![name.clone()]));
                    }
                    for ik in inner {
                        let Some(iname) = v.key_text(&ik) else { continue };
                        push(&mut cols, format!("{name}.{iname}"), ColKind::Keys(vec![name.clone(), iname]));
                    }
                } else {
                    push(&mut cols, name.clone(), ColKind::Keys(vec![name]));
                }
            }
        }
        if has_value || cols.len() == 1 {
            cols.insert(1, Column { name: if xml { "text()".into() } else { "value".into() }, kind: ColKind::Value });
        }
        Table { container: c, from, to, columns: cols, xml }
    }

    pub fn rows(&self) -> u64 {
        self.to - self.from
    }

    /// Строки [first, first+n) как дети контейнера.
    pub fn row_children(&self, v: &View, first: u64, n: usize) -> Vec<Child> {
        let a = self.from + first;
        if a >= self.to {
            return vec![];
        }
        v.children(&self.container, a, n.min((self.to - a) as usize))
    }

    /// Смещение строки `i` в документе (чтобы показать её в дереве).
    pub fn row_offset(&self, v: &View, i: u64) -> Option<u64> {
        self.row_children(v, i, 1).pop().map(|c| c.value.start)
    }

    /// Ячейки строки. `max_chars` — обрезка для показа (usize::MAX — полностью, для CSV).
    pub fn cells(&self, v: &View, row: &Child, max_chars: usize) -> Vec<String> {
        let map = if !self.xml && row.kind == ValueKind::Object { Some(object_map(v, row)) } else { None };
        let xkids: Option<Vec<Child>> = if self.xml && row.kind == ValueKind::Element {
            Some(v.children(&v.container(row.value.start), 0, usize::MAX))
        } else {
            None
        };
        self.columns
            .iter()
            .map(|col| match &col.kind {
                ColKind::RowKey => match (&self.container.kind, v.key_text(row)) {
                    (CKind::Object, Some(k)) => k,
                    _ => row.index.to_string(),
                },
                ColKind::Value => {
                    if self.xml {
                        match &xkids {
                            Some(kids) => kids
                                .iter()
                                .filter(|k| matches!(k.kind, ValueKind::Text | ValueKind::CData))
                                .map(|k| crate::xml::node_text(v, k, max_chars).0)
                                .collect::<Vec<_>>()
                                .join(" "),
                            None => crate::xml::node_text(v, row, max_chars).0,
                        }
                    } else if row.kind == ValueKind::Object {
                        String::new()
                    } else {
                        cell_text(v, row, max_chars)
                    }
                }
                ColKind::Keys(path) => {
                    let Some(m) = &map else { return String::new() };
                    let Some(first) = m.get(&path[0]) else { return String::new() };
                    if path.len() == 1 {
                        return cell_text(v, first, max_chars);
                    }
                    if first.kind != ValueKind::Object {
                        return String::new();
                    }
                    let inner = object_map(v, first);
                    inner.get(&path[1]).map(|c| cell_text(v, c, max_chars)).unwrap_or_default()
                }
                ColKind::Attr(name) => xkids
                    .as_ref()
                    .and_then(|ks| ks.iter().find(|k| k.kind == ValueKind::Attribute && v.key_text(k).as_deref() == Some(name)))
                    .map(|k| crate::xml::node_text(v, k, max_chars).0)
                    .unwrap_or_default(),
                ColKind::Elem(name) => xkids
                    .as_ref()
                    .and_then(|ks| ks.iter().find(|k| k.kind == ValueKind::Element && v.key_text(k).as_deref() == Some(name)))
                    .map(|k| xml_text(v, k, max_chars))
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// Выгрузить таблицу в CSV. `sep` — разделитель (',' или ';'), `bom` — UTF-8 BOM
    /// (нужен Excel, чтобы понять кириллицу). Ok(false) — отменено.
    pub fn export_csv(&self, v: &View, sep: u8, bom: bool, w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
        let mut out = std::io::BufWriter::with_capacity(1 << 20, w);
        if bom {
            out.write_all(b"\xEF\xBB\xBF")?;
        }
        let names: Vec<String> = self.columns.iter().map(|c| c.name.clone()).collect();
        write_csv_row(&mut out, &names, sep)?;
        let total = self.rows();
        let mut i = 0u64;
        while i < total {
            let rows = self.row_children(v, i, BATCH);
            if rows.is_empty() {
                break;
            }
            for r in &rows {
                write_csv_row(&mut out, &self.cells(v, r, usize::MAX), sep)?;
            }
            i += rows.len() as u64;
            if !progress(i, total) {
                return Ok(false);
            }
        }
        out.flush()?;
        Ok(true)
    }

    /// «таблиця: 1500 рядків × 7 колонок»
    pub fn describe(&self) -> String {
        let (r, c) = (self.rows(), self.columns.len());
        tr!("{r} рядків × {c} колонок", "{r} строк × {c} колонок", "{r} rows × {c} columns")
    }
}

/// Текст ячейки: строки — раскодированные, числа и т.п. — как есть,
/// объекты и массивы — сжатым JSON.
fn cell_text(v: &View, c: &Child, max_chars: usize) -> String {
    match c.kind {
        ValueKind::String => v.string_value(c.value, max_chars).0,
        ValueKind::Object | ValueKind::Array => {
            let raw = v.raw(c.value);
            let mut out = Vec::new();
            if max_chars == usize::MAX {
                crate::format::minify(raw, &mut out);
            } else {
                crate::format::minify(&raw[..raw.len().min(max_chars.saturating_mul(4))], &mut out);
            }
            let s = String::from_utf8_lossy(&out).into_owned();
            if s.chars().count() > max_chars { s.chars().take(max_chars).collect::<String>() + "…" } else { s }
        }
        _ => {
            let s = String::from_utf8_lossy(v.raw(c.value)).into_owned();
            if s.len() > max_chars { s.chars().take(max_chars).collect() } else { s }
        }
    }
}

/// Текст элемента XML (только непосредственный текст и CDATA).
fn xml_text(v: &View, el: &Child, max_chars: usize) -> String {
    let c = v.container(el.value.start);
    let mut s = String::new();
    for k in v.children(&c, 0, usize::MAX) {
        if matches!(k.kind, ValueKind::Text | ValueKind::CData) {
            s.push_str(&crate::xml::node_text(v, &k, max_chars).0);
            if s.len() >= max_chars {
                break;
            }
        }
    }
    s
}

fn write_csv_row(w: &mut dyn Write, cells: &[String], sep: u8) -> std::io::Result<()> {
    for (i, c) in cells.iter().enumerate() {
        if i > 0 {
            w.write_all(&[sep])?;
        }
        let needs = c.bytes().any(|b| b == sep || b == b'"' || b == b'\n' || b == b'\r') || c.starts_with(' ') || c.ends_with(' ');
        if needs {
            w.write_all(b"\"")?;
            w.write_all(c.replace('"', "\"\"").as_bytes())?;
            w.write_all(b"\"")?;
        } else {
            w.write_all(c.as_bytes())?;
        }
    }
    w.write_all(b"\r\n")
}
