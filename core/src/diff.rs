//! Структурное сравнение двух документов (JSON с JSON, XML с XML).
//!
//! Идём по обоим деревьям одновременно, лениво, как и всё остальное:
//! - одинаковые по байтам значения не разбираем (сравнение двух копий
//!   файла на 500 МБ — это одно сравнение памяти);
//! - у объектов JSON дети сопоставляются по ключу, у элементов XML — по имени
//!   и номеру среди одноимённых, атрибуты — по имени. Если порядок ключей
//!   совпадает (обычно так), дополнительная память не нужна; переставленные
//!   ключи ждут пару в небольшой таблице;
//! - массивы и строки NDJSON сравниваются по номеру.
//!
//! Числа сравниваются по значению (1.0 = 1), строки — после разбора escape.

use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::{tr, CKind};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// Есть только во втором файле.
    Added,
    /// Есть только в первом.
    Removed,
    /// Есть в обоих, но разное значение (или тип).
    Changed,
}

#[derive(Clone, Debug)]
pub struct Diff {
    pub kind: DiffKind,
    /// Путь: `$.users[3].name` или `/catalog/book[2]/@id`.
    pub path: String,
    /// Где показать отличие в первом файле: сам узел, а для добавленного — его родитель.
    pub left: u64,
    /// Узел во втором файле (нет для удалённого).
    pub right: Option<u64>,
    /// Короткие представления значений («было» / «стало»).
    pub left_text: String,
    pub right_text: String,
}

pub struct DiffOptions {
    /// Не больше стольких отличий (дальше сравнение останавливается).
    pub max: usize,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions { max: 100_000 }
    }
}

pub struct DiffResult {
    pub diffs: Vec<Diff>,
    /// Отличий больше, чем `max`: показаны первые.
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Cancelled;

const CHUNK: usize = 1000;
const PREVIEW: usize = 120;

struct Ctx<'a, 'p> {
    a: View<'a>,
    b: View<'a>,
    xml: bool,
    opts: &'p DiffOptions,
    /// (порядок в первом файле, отличие): в конце сортируем, чтобы список шёл по документу
    out: Vec<(u64, Diff)>,
    full: bool,
    steps: u64,
    total: u64,
    progress: &'p mut dyn FnMut(u64, u64) -> bool,
}

/// Признак «остановиться»: отмена или достигнут предел.
enum Stop {
    Full,
    Cancel,
}

type R = Result<(), Stop>;

/// Сравнить два документа. `progress(сделано, всего)` по первому файлу; false — отмена.
pub fn diff(a: &View, b: &View, opts: &DiffOptions, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<DiffResult, Cancelled> {
    let mut cx = Ctx {
        a: *a,
        b: *b,
        xml: a.idx.xml,
        opts,
        out: Vec::new(),
        full: false,
        steps: 0,
        total: a.data.len() as u64,
        progress,
    };
    let ra = a.root();
    let rb = b.root();
    let r = if a.idx.xml != b.idx.xml {
        // JSON с XML не сравниваем по смыслу: просто «весь документ другой»
        cx.push(DiffKind::Changed, "/".into(), 0, Some(0), describe_doc(a), describe_doc(b));
        Ok(())
    } else if cx.xml {
        cx.keyed(&ra, &rb, "", 0)
    } else if ra.child_count == 1 && rb.child_count == 1 {
        let ca = &a.children(&ra, 0, 1)[0];
        let cb = &b.children(&rb, 0, 1)[0];
        cx.value(ca, cb, "$", 0)
    } else {
        cx.positional(&ra, &rb, "$", 0)
    };
    match r {
        Err(Stop::Cancel) => Err(Cancelled),
        _ => {
            (cx.progress)(cx.total, cx.total);
            let mut out = cx.out;
            out.sort_by_key(|(k, _)| *k);
            Ok(DiffResult { diffs: out.into_iter().map(|(_, d)| d).collect(), truncated: cx.full })
        }
    }
}

fn describe_doc(v: &View) -> String {
    if v.idx.xml { "XML".into() } else { "JSON".into() }
}

impl<'a, 'p> Ctx<'a, 'p> {
    fn push(&mut self, kind: DiffKind, path: String, left: u64, right: Option<u64>, left_text: String, right_text: String) {
        self.push_at(left, kind, path, left, right, left_text, right_text);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_at(&mut self, order: u64, kind: DiffKind, path: String, left: u64, right: Option<u64>, left_text: String, right_text: String) {
        self.out.push((order, Diff { kind, path, left, right, left_text, right_text }));
    }

    fn check(&mut self, pos: u64) -> R {
        if self.out.len() >= self.opts.max {
            self.full = true;
            return Err(Stop::Full);
        }
        self.steps += 1;
        if self.steps % 512 == 0 && !(self.progress)(pos, self.total) {
            return Err(Stop::Cancel);
        }
        Ok(())
    }

    fn offset(&self, ch: &Child) -> u64 {
        if self.xml { ch.value.start } else { ch.key.map_or(ch.value.start, |k| k.start) }
    }

    fn preview(v: &View, ch: &Child) -> String {
        v.preview(ch, PREVIEW)
    }

    fn removed(&mut self, ch: &Child, path: String) -> R {
        self.check(ch.value.end)?;
        let t = Self::preview(&self.a, ch);
        let off = self.offset(ch);
        self.push(DiffKind::Removed, path, off, None, t, String::new());
        Ok(())
    }

    /// `parent_left` — где показать в первом файле, `order` — конец родителя
    /// (добавленное идёт в списке после всего, что есть в родителе).
    fn added(&mut self, ch: &Child, path: String, parent_left: u64, order: u64) -> R {
        self.check(parent_left)?;
        let t = Self::preview(&self.b, ch);
        let off = self.offset_b(ch);
        self.push_at(order.saturating_sub(1), DiffKind::Added, path, parent_left, Some(off), String::new(), t);
        Ok(())
    }

    fn offset_b(&self, ch: &Child) -> u64 {
        if self.xml { ch.value.start } else { ch.key.map_or(ch.value.start, |k| k.start) }
    }

    /// Сравнить два значения с одним и тем же путём.
    fn value(&mut self, ca: &Child, cb: &Child, path: &str, _parent_left: u64) -> R {
        self.check(ca.value.start)?;
        let ra = self.a.raw(ca.value);
        let rb = self.b.raw(cb.value);
        if ra == rb {
            return Ok(());
        }
        let same_kind = ca.kind == cb.kind;
        let container = matches!(ca.kind, ValueKind::Object | ValueKind::Array | ValueKind::Element);
        if same_kind && container {
            let a = self.a.container(ca.value.start);
            let b = self.b.container(cb.value.start);
            let here = self.offset(ca);
            return match ca.kind {
                ValueKind::Array => self.positional(&a, &b, path, here),
                _ => self.keyed(&a, &b, path, here),
            };
        }
        if same_kind && self.scalar_equal(ca, cb) {
            return Ok(());
        }
        let (lt, rt) = (Self::preview(&self.a, ca), Self::preview(&self.b, cb));
        let (l, r) = (self.offset(ca), self.offset_b(cb));
        self.push(DiffKind::Changed, path.to_string(), l, Some(r), lt, rt);
        Ok(())
    }

    fn scalar_equal(&self, ca: &Child, cb: &Child) -> bool {
        if self.xml {
            let (x, _) = crate::xml::node_text(&self.a, ca, usize::MAX);
            let (y, _) = crate::xml::node_text(&self.b, cb, usize::MAX);
            return x.trim() == y.trim();
        }
        match ca.kind {
            ValueKind::String => self.a.string_value(ca.value, usize::MAX).0 == self.b.string_value(cb.value, usize::MAX).0,
            ValueKind::Number => {
                let x = std::str::from_utf8(self.a.raw(ca.value)).ok().and_then(|s| s.trim().parse::<f64>().ok());
                let y = std::str::from_utf8(self.b.raw(cb.value)).ok().and_then(|s| s.trim().parse::<f64>().ok());
                matches!((x, y), (Some(x), Some(y)) if x == y)
            }
            _ => self.a.raw(ca.value).trim_ascii() == self.b.raw(cb.value).trim_ascii(),
        }
    }

    /// Массив (или строки NDJSON): по номеру.
    fn positional(&mut self, a: &ContainerInfo, b: &ContainerInfo, path: &str, here: u64) -> R {
        let item = |i: u64| format!("{path}[{i}]");
        let n = a.child_count.max(b.child_count);
        let mut from = 0u64;
        while from < n {
            let la = if from < a.child_count { self.a.children(a, from, CHUNK) } else { Vec::new() };
            let lb = if from < b.child_count { self.b.children(b, from, CHUNK) } else { Vec::new() };
            let m = la.len().max(lb.len());
            if m == 0 {
                break;
            }
            for k in 0..m {
                let i = from + k as u64;
                match (la.get(k), lb.get(k)) {
                    (Some(x), Some(y)) => self.value(x, y, &item(i), here)?,
                    (Some(x), None) => self.removed(x, item(i))?,
                    (None, Some(y)) => self.added(y, item(i), here, a.end)?,
                    (None, None) => {}
                }
            }
            from += m as u64;
        }
        Ok(())
    }

    /// Ключ ребёнка для сопоставления и сегмент пути; None — не сравниваем
    /// (комментарии, инструкции, пустой текст).
    fn key_of(&self, v: &View, ch: &Child, seen: &mut HashMap<String, u32>, top_xml: bool) -> Option<(String, String)> {
        if !self.xml {
            let k = v.string_value(ch.key?, usize::MAX).0;
            let seg = json_key_segment(&k);
            return Some((k, seg));
        }
        let (base, seg_base) = match ch.kind {
            ValueKind::Attribute => {
                let n = crate::xml::name_text(v, ch);
                return Some((format!("@{n}"), format!("/@{n}")));
            }
            ValueKind::Element => {
                let n = crate::xml::name_text(v, ch);
                (n.clone(), format!("/{n}"))
            }
            ValueKind::Text | ValueKind::CData => {
                let (t, _) = crate::xml::node_text(v, ch, 64);
                if t.trim().is_empty() {
                    return None;
                }
                ("#text".to_string(), "/text()".to_string())
            }
            _ => return None,
        };
        let c = seen.entry(base.clone()).or_insert(0);
        *c += 1;
        let seg = if top_xml && ch.kind == ValueKind::Element { seg_base } else { format!("{seg_base}[{c}]") };
        Some((format!("{base}\u{0}{c}"), seg))
    }

    /// Объект JSON, элемент XML или корень XML: по ключу.
    fn keyed(&mut self, a: &ContainerInfo, b: &ContainerInfo, path: &str, here: u64) -> R {
        let top_xml = self.xml && a.kind == CKind::Document;
        let (mut seen_a, mut seen_b) = (HashMap::new(), HashMap::new());
        // ключи, которым пока не нашлось пары: ключ -> (ребёнок, сегмент пути)
        let mut wait_a: HashMap<String, (Child, String)> = HashMap::new();
        let mut wait_b: HashMap<String, (Child, String)> = HashMap::new();
        let (mut ia, mut ib) = (0u64, 0u64);
        loop {
            let la = if ia < a.child_count { self.a.children(a, ia, CHUNK) } else { Vec::new() };
            let lb = if ib < b.child_count { self.b.children(b, ib, CHUNK) } else { Vec::new() };
            if la.is_empty() && lb.is_empty() {
                break;
            }
            ia += la.len() as u64;
            ib += lb.len() as u64;
            let (va, vb) = (self.a, self.b);
            let ka: Vec<_> = la.into_iter().filter_map(|c| self.key_of(&va, &c, &mut seen_a, top_xml).map(|k| (c, k))).collect();
            let kb: Vec<_> = lb.into_iter().filter_map(|c| self.key_of(&vb, &c, &mut seen_b, top_xml).map(|k| (c, k))).collect();
            let mut ita = ka.into_iter();
            let mut itb = kb.into_iter();
            loop {
                let (x, y) = (ita.next(), itb.next());
                if x.is_none() && y.is_none() {
                    break;
                }
                match (x, y) {
                    (Some((ca, (ka, sa))), Some((cb, (kb, _)))) if ka == kb => {
                        self.value(&ca, &cb, &format!("{path}{sa}"), here)?;
                    }
                    (x, y) => {
                        if let Some((ca, (ka, sa))) = x {
                            match wait_b.remove(&ka) {
                                Some((cb, _)) => self.value(&ca, &cb, &format!("{path}{sa}"), here)?,
                                None => {
                                    wait_a.insert(ka, (ca, sa));
                                }
                            }
                        }
                        if let Some((cb, (kb, sb))) = y {
                            match wait_a.remove(&kb) {
                                Some((ca, sa)) => self.value(&ca, &cb, &format!("{path}{sa}"), here)?,
                                None => {
                                    wait_b.insert(kb, (cb, sb));
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut rest_a: Vec<_> = wait_a.into_values().collect();
        rest_a.sort_by_key(|(c, _)| c.index);
        for (c, s) in rest_a {
            self.removed(&c, format!("{path}{s}"))?;
        }
        let mut rest_b: Vec<_> = wait_b.into_values().collect();
        rest_b.sort_by_key(|(c, _)| c.index);
        for (c, s) in rest_b {
            self.added(&c, format!("{path}{s}"), here, a.end)?;
        }
        Ok(())
    }
}

fn json_key_segment(k: &str) -> String {
    let ident = !k.is_empty()
        && k.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        && !k.chars().next().unwrap().is_ascii_digit();
    if ident {
        format!(".{k}")
    } else {
        format!("[\"{}\"]", k.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Краткий итог для строки состояния: «12 отличий: 3 добавлено, 2 удалено, 7 изменено».
pub fn summary(r: &DiffResult) -> String {
    if r.diffs.is_empty() {
        return tr!("Відмінностей немає", "Отличий нет", "No differences");
    }
    let n = r.diffs.len();
    let add = r.diffs.iter().filter(|d| d.kind == DiffKind::Added).count();
    let del = r.diffs.iter().filter(|d| d.kind == DiffKind::Removed).count();
    let ch = n - add - del;
    let more = if r.truncated { "+" } else { "" };
    tr!(
        "Відмінностей: {n}{more} (додано {add}, видалено {del}, змінено {ch})",
        "Отличий: {n}{more} (добавлено {add}, удалено {del}, изменено {ch})",
        "Differences: {n}{more} ({add} added, {del} removed, {ch} changed)"
    )
}

/// Значок вида отличия для списка.
pub fn sign(k: DiffKind) -> &'static str {
    match k {
        DiffKind::Added => "+",
        DiffKind::Removed => "−",
        DiffKind::Changed => "≠",
    }
}
