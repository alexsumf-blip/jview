//! Модель дерева для интерфейса (без привязки к Win32).
//!
//! Контейнер с большим числом детей показывается группами:
//! до 1000 детей — напрямую; больше — диапазонами [0…999], [1000…1999]...,
//! а для миллионов — вложенными диапазонами по 1000^k.

use crate::{format, tr, CKind, Child, ContainerInfo, ValueKind, View};

pub const GROUP: u64 = 1000;

#[derive(Clone, Debug)]
pub enum Node {
    /// Значение JSON. `in_array`: показывать номер вместо ключа.
    Value { child: Child, in_array: bool },
    /// Диапазон детей контейнера [from, to).
    Group { container: ContainerInfo, from: u64, to: u64 },
}

/// Размер шага группировки для диапазона из `n` элементов (n > GROUP).
fn step(n: u64) -> u64 {
    let mut s = 1u64;
    while n.div_ceil(s) > GROUP {
        s *= GROUP;
    }
    s
}

/// Дети диапазона [from, to) контейнера `c`.
pub fn range_children(v: &View, c: &ContainerInfo, from: u64, to: u64) -> Vec<Node> {
    let n = to - from;
    // номер показываем у элементов массива и у строк NDJSON
    let in_array = match c.kind {
        CKind::Object => false,
        CKind::Array => true,
        CKind::Document => c.child_count > 1 && !v.idx.xml,
        CKind::Element => false,
    };
    if n <= GROUP {
        return v.children(c, from, n as usize).into_iter().map(|child| Node::Value { child, in_array }).collect();
    }
    let s = step(n);
    let mut out = Vec::new();
    let mut a = from;
    while a < to {
        let b = (a + s).min(to);
        out.push(Node::Group { container: *c, from: a, to: b });
        a = b;
    }
    out
}

/// Верхний уровень дерева.
pub fn top_level(v: &View) -> Vec<Node> {
    let r = v.root();
    range_children(v, &r, 0, r.child_count)
}

/// Какой узел верхнего уровня раскрыть сразу после открытия:
/// единственное значение JSON или корневой элемент XML (комментарии рядом не мешают).
pub fn main_root(v: &View, top: &[Node]) -> Option<usize> {
    if top.len() == 1 {
        return Some(0);
    }
    if v.idx.xml {
        let els: Vec<usize> = top
            .iter()
            .enumerate()
            .filter(|(_, n)| matches!(n, Node::Value { child, .. } if child.kind == ValueKind::Element))
            .map(|(i, _)| i)
            .collect();
        if els.len() == 1 {
            return Some(els[0]);
        }
    }
    None
}

pub fn is_container(k: ValueKind) -> bool {
    matches!(k, ValueKind::Object | ValueKind::Array | ValueKind::Element)
}

/// Есть ли у узла дети (для значка «+»).
pub fn has_children(v: &View, n: &Node) -> bool {
    match n {
        Node::Group { .. } => true,
        Node::Value { child, .. } => is_container(child.kind) && v.container(child.value.start).child_count > 0,
    }
}

pub fn expand(v: &View, n: &Node) -> Vec<Node> {
    match n {
        Node::Group { container, from, to } => range_children(v, container, *from, *to),
        Node::Value { child, .. } => {
            if !is_container(child.kind) {
                return vec![];
            }
            let c = v.container(child.value.start);
            range_children(v, &c, 0, c.child_count)
        }
    }
}

pub fn label(v: &View, n: &Node) -> String {
    match n {
        Node::Group { from, to, .. } => format!("[{} … {}]", from, to - 1),
        Node::Value { child, .. } if v.idx.xml => crate::xml::label(v, child),
        Node::Value { child, in_array } => {
            let preview = v.preview(child, 120);
            match v.key_text(child) {
                Some(k) => format!("{k}: {preview}"),
                None if *in_array => format!("[{}] {preview}", child.index),
                None => preview,
            }
        }
    }
}

/// Позиции в дереве (номер среди детей на каждом уровне) для ребёнка `index`
/// контейнера с `count` детьми — с учётом групп.
pub fn positions_for_index(count: u64, index: u64) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut from, mut to) = (0u64, count);
    loop {
        let n = to - from;
        if n <= GROUP {
            out.push((index - from) as usize);
            return out;
        }
        let s = step(n);
        let g = (index - from) / s;
        out.push(g as usize);
        from += g * s;
        to = (from + s).min(to);
    }
}

/// Позиции в дереве (от верхнего уровня), по которым надо пройти, чтобы
/// добраться до узла, содержащего смещение `off`.
pub fn reveal_positions(v: &View, off: u64) -> Vec<usize> {
    let loc = v.locate(off);
    let mut out = Vec::new();
    let mut count = v.root().child_count;
    for step in &loc.path {
        out.extend(positions_for_index(count, step.index));
        if is_container(step.kind) {
            count = v.container(step.value.start).child_count;
        }
    }
    out
}

/// Смещение узла в документе: по нему узел можно найти снова (`reveal_positions`),
/// в том числе после того, как файл открыт заново.
pub fn node_offset(v: &View, n: &Node) -> Option<u64> {
    match n {
        Node::Value { child, .. } => Some(child.key.map_or(child.value.start, |k| k.start)),
        Node::Group { container, from, .. } => v.children(container, *from, 1).first().map(|c| c.key.map_or(c.value.start, |k| k.start)),
    }
}

/// Позиции в дереве до последнего элемента: последняя строка NDJSON или
/// последний элемент главного контейнера (массива, объекта, корня XML).
/// Нужно для слежения за файлом, как `tail -f`.
pub fn end_positions(v: &View) -> Vec<usize> {
    let root = v.root();
    if root.child_count == 0 {
        return Vec::new();
    }
    let top = top_level(v);
    let main = if root.child_count == 1 { Some(0) } else { main_root(v, &top) };
    let Some(m) = main else {
        return positions_for_index(root.child_count, root.child_count - 1);
    };
    let mut out = positions_for_index(root.child_count, m as u64);
    if let Some(ch) = v.children(&root, m as u64, 1).first() {
        if is_container(ch.kind) {
            let c = v.container(ch.value.start);
            if c.child_count > 0 {
                out.extend(positions_for_index(c.child_count, c.child_count - 1));
            }
        }
    }
    out
}

pub fn human_size(n: u64) -> String {
    let f = n as f64;
    if f >= 1073741824.0 {
        let x = f / 1073741824.0;
        tr!("{x:.2} ГБ", "{x:.2} ГБ", "{x:.2} GB")
    } else if f >= 1048576.0 {
        let x = f / 1048576.0;
        tr!("{x:.1} МБ", "{x:.1} МБ", "{x:.1} MB")
    } else if f >= 1024.0 {
        let x = f / 1024.0;
        tr!("{x:.1} КБ", "{x:.1} КБ", "{x:.1} KB")
    } else {
        tr!("{n} Б", "{n} Б", "{n} B")
    }
}

/// Полный текст значения для просмотра (объекты — отформатированы),
/// не больше `max_bytes` (примерно). Коды `\uXXXX` в объектах раскодируются.
pub fn value_text(v: &View, n: &Node, max_bytes: usize) -> String {
    value_text_ex(v, n, max_bytes, true)
}

/// То же, что [`value_text`]; `decode_unicode` — раскодировать ли `\uXXXX`
/// в строках внутри объектов и массивов JSON.
pub fn value_text_ex(v: &View, n: &Node, max_bytes: usize, decode_unicode: bool) -> String {
    match n {
        Node::Group { from, to, .. } => {
            let (last, n) = (to - 1, to - from);
            tr!("Елементи з {from} по {last} ({n} шт.)", "Элементы с {from} по {last} ({n} шт.)", "Items {from} to {last} ({n} total)")
        }
        Node::Value { child, .. } if v.idx.xml => match child.kind {
            ValueKind::Element => {
                let raw = v.raw(child.value);
                let mut out = Vec::new();
                let cut = crate::xml::pretty(raw, "  ", max_bytes, &mut out);
                let mut s = String::from_utf8_lossy(&out).into_owned();
                if cut {
                    let (shown, total) = (human_size(out.len() as u64), human_size(raw.len() as u64));
                    s.push_str(&tr!(
                        "\n\n…(показано {shown} з {total}; виберіть вкладений вузол)",
                        "\n\n…(показано {shown} из {total}; выберите вложенный узел)",
                        "\n\n…(showing {shown} of {total}; select a nested node)"
                    ));
                }
                s
            }
            _ => {
                let (s, cut) = crate::xml::node_text(v, child, max_bytes);
                if cut { s + &tr!("\n…(обрізано)", "\n…(обрезано)", "\n…(truncated)") } else { s }
            }
        },
        Node::Value { child, .. } => match child.kind {
            ValueKind::String => {
                let (s, cut) = v.string_value(child.value, max_bytes);
                if cut { s + &tr!("\n…(обрізано)", "\n…(обрезано)", "\n…(truncated)") } else { s }
            }
            ValueKind::Object | ValueKind::Array => {
                let raw = v.raw(child.value);
                let mut out = Vec::new();
                let cut = format::pretty_ex(raw, "  ", max_bytes, decode_unicode, &mut out);
                let mut s = String::from_utf8_lossy(&out).into_owned();
                if cut {
                    let (shown, total) = (human_size(out.len() as u64), human_size(raw.len() as u64));
                    s.push_str(&tr!(
                        "\n\n…(показано {shown} з {total}; виберіть вкладений вузол)",
                        "\n\n…(показано {shown} из {total}; выберите вложенный узел)",
                        "\n\n…(showing {shown} of {total}; select a nested node)"
                    ));
                }
                s
            }
            _ => String::from_utf8_lossy(v.raw(child.value)).into_owned(),
        },
    }
}

/// Значение для копирования: строки — раскодированные, остальное — как в файле.
/// None, если значение больше `max_bytes`.
pub fn copy_text(v: &View, n: &Node, max_bytes: usize) -> Option<String> {
    match n {
        Node::Group { .. } => None,
        Node::Value { child, .. } => {
            if child.value.len() as usize > max_bytes {
                return None;
            }
            if v.idx.xml {
                return Some(match child.kind {
                    ValueKind::Element => String::from_utf8_lossy(v.raw(child.value)).into_owned(),
                    _ => crate::xml::node_text(v, child, usize::MAX).0,
                });
            }
            Some(match child.kind {
                ValueKind::String => v.string_value(child.value, usize::MAX).0,
                _ => String::from_utf8_lossy(v.raw(child.value)).into_owned(),
            })
        }
    }
}

/// Краткое описание: «объект, 8 полей, 1.2 КБ».
pub fn describe(v: &View, n: &Node) -> String {
    match n {
        Node::Group { from, to, .. } => {
            let n = to - from;
            tr!("діапазон, {n} ел.", "диапазон, {n} эл.", "range, {n} items")
        }
        Node::Value { child, .. } if v.idx.xml => crate::xml::describe(v, child, human_size(child.value.len())),
        Node::Value { child, .. } => {
            let size = human_size(child.value.len());
            match child.kind {
                ValueKind::Object => {
                    let n = v.container(child.value.start).child_count;
                    tr!("об'єкт, {n} полів, {size}", "объект, {n} полей, {size}", "object, {n} fields, {size}")
                }
                ValueKind::Array => {
                    let n = v.container(child.value.start).child_count;
                    tr!("масив, {n} ел., {size}", "массив, {n} эл., {size}", "array, {n} items, {size}")
                }
                ValueKind::String => tr!("рядок, {size}", "строка, {size}", "string, {size}"),
                ValueKind::Number => tr!("число", "число", "number"),
                ValueKind::Bool => tr!("логічне", "логическое", "boolean"),
                ValueKind::Null => "null".into(),
                ValueKind::Invalid => tr!("помилка", "ошибка", "error"),
                _ => String::new(),
            }
        }
    }
}

/// Путь узла: "$.users[48211].name" или "$.users[1000…1999]" для диапазона.
pub fn node_path(v: &View, n: &Node) -> String {
    match n {
        Node::Value { child, .. } => v.path_string(&v.locate(child.value.start).path),
        Node::Group { container, from, to } => {
            let base = if container.kind == CKind::Document { "$".to_string() } else { v.path_string(&v.locate(container.start).path) };
            format!("{base}[{from}…{}]", to - 1)
        }
    }
}

/// Ключ (для детей объекта) или номер.
pub fn key_text(v: &View, n: &Node) -> Option<String> {
    match n {
        Node::Value { child, .. } if v.idx.xml => Some(v.key_text(child).unwrap_or_default()),
        Node::Value { child, .. } => Some(v.key_text(child).unwrap_or_else(|| child.index.to_string())),
        Node::Group { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index;

    #[test]
    fn steps() {
        assert_eq!(step(1001), 1000);
        assert_eq!(step(1_000_000), 1000);
        assert_eq!(step(1_000_001), 1_000_000);
        assert_eq!(step(114_195_046), 1_000_000);
        assert_eq!(positions_for_index(500, 499), vec![499]);
        assert_eq!(positions_for_index(9_085_407, 8_000_123), vec![8, 0, 123]);
        assert_eq!(positions_for_index(2500, 2499), vec![2, 499]);
    }

    #[test]
    fn grouping_matches_positions() {
        let mut s = String::from("[");
        for i in 0..2_345_678u64 {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&i.to_string());
        }
        s.push(']');
        let idx = index::build(s.as_bytes(), &mut |_, _| true).unwrap();
        let v = View { data: s.as_bytes(), idx: &idx };
        let top = top_level(&v);
        assert_eq!(top.len(), 1);
        for target in [0u64, 999, 1000, 1_234_567, 2_345_677] {
            let mut node = top[0].clone();
            for p in positions_for_index(2_345_678, target) {
                node = expand(&v, &node)[p].clone();
            }
            assert_eq!(label(&v, &node), format!("[{target}] {target}"));
        }
        let groups = expand(&v, &top[0]);
        assert_eq!(groups.len(), 3);
        assert_eq!(label(&v, &groups[2]), "[2000000 … 2345677]");
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::*;
    use crate::index;

    #[test]
    fn reveal_walks_to_value() {
        let mut s = String::from("{\"meta\":1,\"users\":[");
        for i in 0..5000u64 {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!("{{\"id\":{i},\"name\":\"u{i}\"}}"));
        }
        s.push_str("]}");
        let idx = index::build(s.as_bytes(), &mut |_, _| true).unwrap();
        let v = View { data: s.as_bytes(), idx: &idx };
        let off = s.find("\"u4321\"").unwrap() as u64 + 1;
        let pos = reveal_positions(&v, off);
        let mut list = top_level(&v);
        let mut node = None;
        for p in pos {
            let n = list[p].clone();
            list = expand(&v, &n);
            node = Some(n);
        }
        let n = node.unwrap();
        crate::i18n::set_thread_lang(Some(crate::i18n::Lang::Ru));
        assert_eq!(node_path(&v, &n), "$.users[4321].name");
        assert_eq!(value_text(&v, &n, 100), "u4321");
        assert_eq!(describe(&v, &n), "строка, 7 Б");
    }

    #[test]
    fn value_text_decodes_unicode_option() {
        let s = r#"{"a":{"k":"\u041f\u0440\u0438\u0432\u0435\u0442"}}"#;
        let idx = index::build(s.as_bytes(), &mut |_, _| true).unwrap();
        let v = View { data: s.as_bytes(), idx: &idx };
        let root = top_level(&v).remove(0);
        let a = expand(&v, &root).remove(0);
        assert_eq!(value_text_ex(&v, &a, 1000, true), "{\n  \"k\": \"Привет\"\n}");
        assert_eq!(value_text_ex(&v, &a, 1000, false), "{\n  \"k\": \"\\u041f\\u0440\\u0438\\u0432\\u0435\\u0442\"\n}");
        assert_eq!(value_text(&v, &a, 1000), value_text_ex(&v, &a, 1000, true));
    }
}
