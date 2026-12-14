//! Статистика по файлу: сколько каких значений, глубина, частые ключи,
//! самые тяжёлые ветки и самые длинные массивы.
//!
//! JSON считается за один проход по байтам (как индекс), XML — обходом узлов.

use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::outline::human_size;
use crate::{tr, CKind};
use std::collections::HashMap;

/// Сколько тяжёлых веток и ключей показывать.
pub const TOP: usize = 15;
/// Больше разных ключей не запоминаем (защита памяти на «ключах-идентификаторах»).
const MAX_DISTINCT_KEYS: usize = 200_000;
/// Тяжёлые ветки ищем на этих уровнях (0 — значение верхнего уровня).
const HEAVY_DEPTH: usize = 3;
const REPORT_EVERY: usize = 16 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heavy {
    pub start: u64,
    pub end: u64,
    /// Детей (для массивов — элементов).
    pub items: u64,
    pub path: String,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub xml: bool,
    pub bytes: u64,
    /// JSON: объекты, массивы, строки, числа, логические, null; ключей.
    pub objects: u64,
    pub arrays: u64,
    pub strings: u64,
    pub numbers: u64,
    pub bools: u64,
    pub nulls: u64,
    pub keys: u64,
    /// XML: элементы, атрибуты, текст, CDATA, комментарии, инструкции.
    pub elements: u64,
    pub attributes: u64,
    pub texts: u64,
    pub cdata: u64,
    pub comments: u64,
    pub pis: u64,
    /// Байт в строках / тексте.
    pub text_bytes: u64,
    pub max_depth: u32,
    /// Значений верхнего уровня (строк NDJSON).
    pub top_values: u64,
    /// Частые ключи (для XML — имена элементов) с количеством, по убыванию.
    pub top_keys: Vec<(String, u64)>,
    pub distinct_keys: usize,
    /// Разных ключей больше, чем запоминаем — счёт по ключам приблизительный.
    pub keys_capped: bool,
    /// Самые большие по байтам контейнеры на верхних уровнях.
    pub heavy: Vec<Heavy>,
    /// Массивы (для XML — элементы) с наибольшим числом детей.
    pub longest: Vec<Heavy>,
}

/// Держит TOP лучших по ключу.
/// Кандидатов больше, чем показываем: однотипные (`$.users[*]`) потом схлопываются.
const CANDIDATES: usize = 400;

struct TopN {
    items: Vec<(u64, u64, u64)>, // (вес, start, end/items)
}

impl TopN {
    fn new() -> Self {
        TopN { items: Vec::with_capacity(CANDIDATES + 1) }
    }
    #[inline]
    fn offer(&mut self, weight: u64, start: u64, extra: u64) {
        if self.items.len() == CANDIDATES && self.items.last().is_some_and(|l| l.0 >= weight) {
            return;
        }
        let k = self.items.partition_point(|x| x.0 >= weight);
        self.items.insert(k, (weight, start, extra));
        self.items.truncate(CANDIDATES);
    }
}

/// `$.users[17].tags` → `$.users[*].tags` (для схлопывания однотипных веток).
pub fn generalize(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let b = path.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'[' && b.get(i + 1) == Some(&b'"') {
            // ключ в кавычках — копируем как есть до закрывающей кавычки
            let mut j = i + 2;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let e = (j + 2).min(b.len());
            out.push_str(&path[i..e]);
            i = e;
            continue;
        }
        if b[i] == b'[' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < b.len() && b[j] == b']' {
                out.push_str("[*]");
                i = j + 1;
                continue;
            }
        }
        let ch = path[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Лучшие кандидаты → список без однотипных повторов (не больше TOP).
fn collapse(v: &View, items: &[(u64, u64, u64)], make: impl Fn(&View, u64, u64, u64) -> Heavy) -> Vec<Heavy> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for &(w, s, x) in items {
        let h = make(v, w, s, x);
        if seen.insert(generalize(&h.path)) {
            out.push(h);
            if out.len() == TOP {
                break;
            }
        }
    }
    out
}

struct KeyCount {
    map: HashMap<Vec<u8>, u64>,
    capped: bool,
}

impl KeyCount {
    #[inline]
    fn add(&mut self, k: &[u8]) {
        if let Some(c) = self.map.get_mut(k) {
            *c += 1;
        } else if self.map.len() < MAX_DISTINCT_KEYS {
            self.map.insert(k.to_vec(), 1);
        } else {
            self.capped = true;
        }
    }

    fn top(self, decode: impl Fn(&[u8]) -> String) -> (Vec<(String, u64)>, usize, bool) {
        // одинаковые после раскодирования (\u0061 и a) — один ключ
        let mut merged: HashMap<String, u64> = HashMap::with_capacity(self.map.len());
        for (k, c) in self.map {
            *merged.entry(decode(&k)).or_default() += c;
        }
        let n = merged.len();
        let mut v: Vec<(String, u64)> = merged.into_iter().collect();
        v.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(TOP);
        (v, n, self.capped)
    }
}

/// Посчитать статистику. `progress(сделано, всего)` → false — отмена (None).
pub fn compute(v: &View, progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<Stats> {
    if v.idx.xml { compute_xml(v, progress) } else { compute_json(v, progress) }
}

fn compute_json(v: &View, progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<Stats> {
    use crate::index::{is_ws, skip_string};
    let lim = v.idx.limit as usize;
    let d = &v.data[..lim];
    let mut st = Stats { bytes: lim as u64, ..Default::default() };
    // стек: (начало, объект?, детей)
    let mut stack: Vec<(u64, bool, u64)> = Vec::with_capacity(64);
    let mut heavy = TopN::new();
    let mut longest = TopN::new();
    let mut keys = KeyCount { map: HashMap::new(), capped: false };
    let mut next_report = 0;
    let mut i = 0usize;
    // значение начинается: посчитать его у родителя
    macro_rules! value_start {
        () => {
            match stack.last_mut() {
                Some(top) => top.2 += 1,
                None => st.top_values += 1,
            }
        };
    }
    while i < lim {
        let c = d[i];
        if is_ws(c) || c == b',' || c == b':' {
            i += 1;
            continue;
        }
        if i >= next_report {
            if !progress(i as u64, lim as u64) {
                return None;
            }
            next_report = i + REPORT_EVERY;
        }
        match c {
            b'"' => {
                let e = skip_string(d, i).unwrap_or(lim);
                // ключ, если дальше двоеточие (и мы внутри объекта)
                let mut j = e;
                while j < lim && is_ws(d[j]) {
                    j += 1;
                }
                if j < lim && d[j] == b':' && stack.last().is_some_and(|t| t.1) {
                    st.keys += 1;
                    keys.add(&d[i + 1..e.saturating_sub(1).max(i + 1)]);
                } else {
                    value_start!();
                    st.strings += 1;
                    st.text_bytes += (e - i).saturating_sub(2) as u64;
                }
                i = j;
            }
            b'{' | b'[' => {
                value_start!();
                if c == b'{' {
                    st.objects += 1;
                } else {
                    st.arrays += 1;
                }
                stack.push((i as u64, c == b'{', 0));
                st.max_depth = st.max_depth.max(stack.len() as u32);
                i += 1;
            }
            b'}' | b']' => {
                if let Some((start, is_obj, n)) = stack.pop() {
                    let end = i as u64 + 1;
                    if stack.len() < HEAVY_DEPTH {
                        heavy.offer(end - start, start, n);
                    }
                    if !is_obj {
                        longest.offer(n, start, n);
                    }
                }
                i += 1;
            }
            b't' | b'f' => {
                value_start!();
                st.bools += 1;
                i += if c == b't' { 4 } else { 5 };
            }
            b'n' => {
                value_start!();
                st.nulls += 1;
                i += 4;
            }
            _ => {
                value_start!();
                st.numbers += 1;
                i += 1;
                while i < lim && matches!(d[i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    i += 1;
                }
            }
        }
    }
    // незакрытые из-за ошибки — до границы
    while let Some((start, is_obj, n)) = stack.pop() {
        if stack.len() < HEAVY_DEPTH {
            heavy.offer(lim as u64 - start, start, n);
        }
        if !is_obj {
            longest.offer(n, start, n);
        }
    }
    let (top, distinct, capped) = keys.top(|k| crate::node::unescape(k, 200).0);
    st.top_keys = top;
    st.distinct_keys = distinct;
    st.keys_capped = capped;
    st.heavy = collapse(v, &heavy.items, |v, w, s, n| Heavy { start: s, end: s + w, items: n, path: path_at(v, s) });
    st.longest = collapse(v, &longest.items, |v, n, s, _| Heavy { start: s, end: v.skip_value(s), items: n, path: path_at(v, s) });
    progress(lim as u64, lim as u64);
    Some(st)
}

/// Путь до значения, начинающегося в `start`.
fn path_at(v: &View, start: u64) -> String {
    v.path_string(&v.locate(start).path)
}

fn compute_xml(v: &View, progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<Stats> {
    let lim = v.idx.limit;
    let mut st = Stats { xml: true, bytes: lim, ..Default::default() };
    let mut heavy = TopN::new();
    let mut longest = TopN::new();
    let mut names = KeyCount { map: HashMap::new(), capped: false };
    let mut next_report = 0u64;
    // стек обхода: (контейнер, следующий номер ребёнка, глубина)
    let root = v.root();
    let mut stack: Vec<(ContainerInfo, u64, u32)> = vec![(root, 0, 0)];
    const BATCH: usize = 1024;
    while let Some((c, from, depth)) = stack.pop() {
        let kids: Vec<Child> = v.children(&c, from, BATCH);
        if kids.len() == BATCH {
            stack.push((c, kids.last().unwrap().index + 1, depth));
        } else if c.kind == CKind::Element {
            let n = from + kids.len() as u64;
            longest.offer(n, c.start, n);
        }
        // детей кладём в обратном порядке, чтобы обходить по порядку
        let mut sub = Vec::new();
        for ch in &kids {
            if ch.value.start >= next_report {
                if !progress(ch.value.start, lim) {
                    return None;
                }
                next_report = ch.value.start + REPORT_EVERY as u64;
            }
            if c.kind == CKind::Document {
                st.top_values += 1;
            }
            match ch.kind {
                ValueKind::Element => {
                    st.elements += 1;
                    if let Some(k) = ch.key {
                        names.add(v.raw(k));
                    }
                    st.max_depth = st.max_depth.max(depth + 1);
                    if (depth as usize) < HEAVY_DEPTH {
                        heavy.offer(ch.value.len(), ch.value.start, 0);
                    }
                    let info = ContainerInfo { start: ch.value.start, end: ch.value.end, kind: CKind::Element, child_count: 0, truncated: false };
                    sub.push((info, 0, depth + 1));
                }
                ValueKind::Attribute => st.attributes += 1,
                ValueKind::Text => {
                    st.texts += 1;
                    st.text_bytes += ch.value.len();
                }
                ValueKind::CData => {
                    st.cdata += 1;
                    st.text_bytes += ch.value.len();
                }
                ValueKind::Comment => st.comments += 1,
                ValueKind::Pi => st.pis += 1,
                _ => {}
            }
        }
        // если контейнер ещё не дочитан, его продолжение уже лежит в стеке выше —
        // дети этой порции идут раньше него
        stack.extend(sub.into_iter().rev());
    }
    let (top, distinct, capped) = names.top(|k| String::from_utf8_lossy(k).into_owned());
    st.top_keys = top;
    st.distinct_keys = distinct;
    st.keys_capped = capped;
    st.heavy = collapse(v, &heavy.items, |v, w, s, _| Heavy { start: s, end: s + w, items: v.container(s).child_count, path: path_at(v, s) });
    st.longest = collapse(v, &longest.items, |v, n, s, _| Heavy { start: s, end: v.skip_value(s), items: n, path: path_at(v, s) });
    progress(lim, lim);
    Some(st)
}

fn pct(part: u64, whole: u64) -> String {
    if whole == 0 {
        return String::new();
    }
    let p = part as f64 * 100.0 / whole as f64;
    if p >= 10.0 { format!("{p:.0}%") } else { format!("{p:.1}%") }
}

/// Отчёт для показа (на языке интерфейса).
pub fn report(st: &Stats) -> String {
    let mut out = String::new();
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    let size = human_size(st.bytes);
    let depth = st.max_depth;
    line(tr!("Розмір даних: {size}", "Размер данных: {size}", "Data size: {size}"));
    if st.top_values > 1 {
        let n = st.top_values;
        line(tr!("Значень верхнього рівня (рядків): {n}", "Значений верхнего уровня (строк): {n}", "Top-level values (lines): {n}"));
    }
    line(tr!("Максимальна глибина: {depth}", "Максимальная глубина: {depth}", "Maximum depth: {depth}"));
    line(String::new());
    let text = human_size(st.text_bytes);
    if st.xml {
        let (e, a, t, c, m, p) = (st.elements, st.attributes, st.texts, st.cdata, st.comments, st.pis);
        line(tr!("Елементів: {e}", "Элементов: {e}", "Elements: {e}"));
        line(tr!("Атрибутів: {a}", "Атрибутов: {a}", "Attributes: {a}"));
        line(tr!("Текстових вузлів: {t} ({text})", "Текстовых узлов: {t} ({text})", "Text nodes: {t} ({text})"));
        if c > 0 {
            line(format!("CDATA: {c}"));
        }
        if m > 0 {
            line(tr!("Коментарів: {m}", "Комментариев: {m}", "Comments: {m}"));
        }
        if p > 0 {
            line(tr!("Інструкцій обробки: {p}", "Инструкций обработки: {p}", "Processing instructions: {p}"));
        }
    } else {
        let (o, a, s, n, b, z, k) = (st.objects, st.arrays, st.strings, st.numbers, st.bools, st.nulls, st.keys);
        let total = o + a + s + n + b + z;
        line(tr!("Усього значень: {total}", "Всего значений: {total}", "Total values: {total}"));
        line(tr!("  об'єктів: {o}", "  объектов: {o}", "  objects: {o}"));
        line(tr!("  масивів: {a}", "  массивов: {a}", "  arrays: {a}"));
        line(tr!("  рядків: {s} ({text})", "  строк: {s} ({text})", "  strings: {s} ({text})"));
        line(tr!("  чисел: {n}", "  чисел: {n}", "  numbers: {n}"));
        line(tr!("  логічних: {b}", "  логических: {b}", "  booleans: {b}"));
        line(format!("  null: {z}"));
        line(tr!("Ключів: {k}", "Ключей: {k}", "Keys: {k}"));
    }
    if !st.top_keys.is_empty() {
        line(String::new());
        let d = st.distinct_keys;
        let more = if st.keys_capped { "+" } else { "" };
        line(if st.xml {
            tr!("Часті імена елементів (усього різних: {d}{more}):", "Частые имена элементов (всего разных: {d}{more}):", "Most frequent element names ({d}{more} distinct):")
        } else {
            tr!("Часті ключі (усього різних: {d}{more}):", "Частые ключи (всего разных: {d}{more}):", "Most frequent keys ({d}{more} distinct):")
        });
        for (k, c) in &st.top_keys {
            line(format!("  {c:>12}  {k}"));
        }
    }
    if !st.heavy.is_empty() {
        line(String::new());
        line(tr!("Найважчі гілки:", "Самые тяжёлые ветки:", "Heaviest branches:"));
        for h in &st.heavy {
            let (sz, p) = (human_size(h.end - h.start), pct(h.end - h.start, st.bytes));
            line(format!("  {sz:>10}  {p:>5}  {}", h.path));
        }
    }
    let longest: Vec<&Heavy> = st.longest.iter().filter(|h| h.items > 1).collect();
    if !longest.is_empty() {
        line(String::new());
        line(if st.xml {
            tr!("Елементи з найбільшою кількістю дітей:", "Элементы с наибольшим числом детей:", "Elements with the most children:")
        } else {
            tr!("Найдовші масиви:", "Самые длинные массивы:", "Longest arrays:")
        });
        for h in longest {
            let n = h.items;
            line(format!("  {n:>12}  {}", h.path));
        }
    }
    out
}
