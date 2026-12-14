#![cfg_attr(not(windows), allow(dead_code))]
//! Модель дерева для интерфейса (без привязки к Win32).
//!
//! Контейнер с большим числом детей показывается группами:
//! до 1000 детей — напрямую; больше — диапазонами [0…999], [1000…1999]...,
//! а для миллионов — вложенными диапазонами по 1000^k.

use jview_core::{CKind, Child, ContainerInfo, ValueKind, View};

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
        CKind::Document => c.child_count > 1,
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

pub fn is_container(k: ValueKind) -> bool {
    matches!(k, ValueKind::Object | ValueKind::Array)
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

#[cfg(test)]
mod tests {
    use super::*;
    use jview_core::index;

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
