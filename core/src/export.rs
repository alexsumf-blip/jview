//! Сохранение в файл: весь документ или один узел — как есть, отформатированным
//! или сжатым (minify). Работает потоково: файлы в гигабайты не загружаются в память.
//!
//! Выход всегда в UTF-8 (если файл был в другой кодировке, он уже перекодирован).

use crate::format::{self, Sink, WriteSink};
use crate::node::{Child, ContainerInfo, Span, ValueKind, View};
use crate::outline::Node;
use crate::CKind;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportMode {
    /// Отформатировать с отступом в 2 пробела.
    Pretty,
    /// Убрать все лишние пробелы.
    Minify,
    /// Байты как в файле.
    AsIs,
    /// В другой формат: YAML, XML (из JSON) или JSON (из XML).
    Convert(crate::transform::Target),
}

impl ExportMode {
    pub fn from_code(c: i32) -> ExportMode {
        match c {
            1 => ExportMode::Minify,
            2 => ExportMode::AsIs,
            3 => ExportMode::Convert(crate::transform::Target::Yaml),
            4 => ExportMode::Convert(crate::transform::Target::Xml),
            5 => ExportMode::Convert(crate::transform::Target::Json),
            _ => ExportMode::Pretty,
        }
    }
}

const INDENT: &str = "  ";
/// Дети контейнера читаются порциями, чтобы не держать миллионы в памяти.
const BATCH: usize = 4096;

/// Добавляет отступ после каждого перевода строки (для значений внутри массива).
struct Indented<'a, 'b> {
    inner: &'a mut WriteSink<'b>,
}

impl Sink for Indented<'_, '_> {
    fn push(&mut self, b: u8) {
        self.inner.push(b);
        if b == b'\n' {
            self.inner.extend_from_slice(INDENT.as_bytes());
        }
    }
    fn extend_from_slice(&mut self, s: &[u8]) {
        let mut rest = s;
        while let Some(k) = memchr::memchr(b'\n', rest) {
            self.inner.extend_from_slice(&rest[..=k]);
            self.inner.extend_from_slice(INDENT.as_bytes());
            rest = &rest[k + 1..];
        }
        self.inner.extend_from_slice(rest);
    }
    fn stop(&mut self, pos: usize) -> bool {
        self.inner.stop(pos)
    }
}

/// Записать одно значение (JSON или элемент XML). true — остановлено (ошибка или отмена).
fn write_value(v: &View, raw: &[u8], mode: ExportMode, out: &mut dyn Sink) -> bool {
    if v.idx.xml {
        return match mode {
            ExportMode::AsIs => {
                out.extend_from_slice(raw);
                out.stop(raw.len())
            }
            ExportMode::Pretty => crate::xml::pretty_to(raw, INDENT, true, out),
            ExportMode::Minify => crate::xml::pretty_to(raw, "", false, out),
            ExportMode::Convert(_) => unreachable!(),
        };
    }
    match mode {
        ExportMode::AsIs => {
            // большие значения — кусками, чтобы работали прогресс и отмена
            for (k, chunk) in raw.chunks(4 << 20).enumerate() {
                out.extend_from_slice(chunk);
                if out.stop(k * (4 << 20) + chunk.len()) {
                    return true;
                }
            }
            false
        }
        ExportMode::Pretty => format::pretty_to(raw, INDENT, out),
        ExportMode::Minify => format::minify_to(raw, out),
        ExportMode::Convert(_) => unreachable!(),
    }
}

/// Записать детей [from, to) контейнера `c`: значения JSON — массивом,
/// строки NDJSON и элементы XML — построчно. true — остановлено.
fn write_range(v: &View, c: &ContainerInfo, from: u64, to: u64, mode: ExportMode, s: &mut WriteSink, origin: u64) -> bool {
    let lines = c.kind == CKind::Document || v.idx.xml;
    if !lines {
        s.push(b'[');
    }
    let mut i = from;
    let mut first = true;
    while i < to {
        let kids: Vec<Child> = v.children(c, i, ((to - i) as usize).min(BATCH));
        if kids.is_empty() {
            break;
        }
        for ch in &kids {
            if v.idx.xml && !matches!(ch.kind, ValueKind::Element | ValueKind::Comment | ValueKind::CData | ValueKind::Pi | ValueKind::Text) {
                continue; // атрибуты диапазону не принадлежат
            }
            if !first {
                if lines {
                    s.push(b'\n');
                } else {
                    s.push(b',');
                }
            }
            if !lines && mode == ExportMode::Pretty {
                s.extend_from_slice(b"\n  ");
            }
            first = false;
            s.rebase(ch.value.start.saturating_sub(origin));
            let raw = v.raw(ch.value);
            let stopped = if !lines && mode == ExportMode::Pretty {
                write_value(v, raw, mode, &mut Indented { inner: s })
            } else {
                write_value(v, raw, mode, s)
            };
            if stopped {
                return true;
            }
        }
        i = kids.last().unwrap().index + 1;
    }
    if !lines {
        if mode == ExportMode::Pretty && !first {
            s.push(b'\n');
        }
        s.push(b']');
    }
    if lines || mode != ExportMode::Minify {
        s.push(b'\n');
    }
    s.error.is_some() || s.cancelled
}

/// Сохранить весь документ. Ok(true) — готово, Ok(false) — отменено.
/// Для NDJSON каждое значение остаётся на своей строке (и при форматировании).
pub fn export_document(v: &View, mode: ExportMode, w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    if let ExportMode::Convert(t) = mode {
        return crate::transform::convert(v, None, t, w, progress);
    }
    let lim = v.idx.limit as usize;
    let mut s = WriteSink::new(w, lim as u64, progress);
    if mode == ExportMode::AsIs || v.idx.xml {
        let stopped = write_value(v, &v.data[..lim], mode, &mut s);
        if !stopped && mode != ExportMode::AsIs {
            s.push(b'\n');
        }
    } else {
        let r = v.root();
        write_range(v, &r, 0, r.child_count, mode, &mut s, 0);
    }
    s.finish()
}

/// Сохранить узел дерева (значение или диапазон). Ok(true) — готово, Ok(false) — отменено.
pub fn export_node(v: &View, n: &Node, mode: ExportMode, w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<bool> {
    if let ExportMode::Convert(t) = mode {
        return crate::transform::convert(v, Some(n), t, w, progress);
    }
    match n {
        Node::Value { child, .. } => {
            let raw = v.raw(child.value);
            let mut s = WriteSink::new(w, raw.len() as u64, progress);
            if v.idx.xml && child.kind != ValueKind::Element {
                // атрибут, текст, комментарий — сохраняем сам текст
                let (t, _) = crate::xml::node_text(v, child, usize::MAX);
                s.extend_from_slice(t.as_bytes());
            } else {
                let stopped = write_value(v, raw, mode, &mut s);
                if !stopped && mode == ExportMode::Pretty {
                    s.push(b'\n');
                }
            }
            s.finish()
        }
        Node::Group { container, from, to } => {
            let total = node_span(v, n).map_or(0, |sp| sp.len());
            let origin = node_span(v, n).map_or(0, |sp| sp.start);
            let mut s = WriteSink::new(w, total, progress);
            write_range(v, container, *from, *to, mode, &mut s, origin);
            s.finish()
        }
    }
}

/// Байты, которые занимает узел в файле (для диапазона — от первого до последнего ребёнка).
pub fn node_span(v: &View, n: &Node) -> Option<Span> {
    match n {
        Node::Value { child, .. } => Some(child.value),
        Node::Group { container, from, to } => {
            let a = v.children(container, *from, 1).pop()?;
            let b = v.children(container, to - 1, 1).pop()?;
            Some(Span { start: a.key.map_or(a.value.start, |k| k.start), end: b.value.end })
        }
    }
}

/// Имя файла по умолчанию для сохранения: «data.pretty.json», «data.min.json»…
pub fn suggested_name(source: &str, mode: ExportMode, xml: bool) -> String {
    let (stem, ext) = match source.rfind('.') {
        Some(k) if k > 0 => (&source[..k], &source[k..]),
        _ => (source, if xml { ".xml" } else { ".json" }),
    };
    // YAML / TOML / JSON5 сохраняются уже как JSON
    let ext = if crate::convert::detect_by_name(source).is_some() { ".json" } else { ext };
    let tag = match mode {
        ExportMode::Pretty => ".pretty",
        ExportMode::Minify => ".min",
        ExportMode::AsIs => ".part",
        ExportMode::Convert(t) => return format!("{stem}{}", t.ext()),
    };
    format!("{stem}{tag}{ext}")
}
