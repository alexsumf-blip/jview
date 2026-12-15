//! Создание схемы по данным: JSON Schema для JSON/NDJSON и XSD для XML.
//!
//! Проходит весь документ (лениво, как проверка) и собирает по каждому месту
//! структуры: какие типы встречаются, какие ключи есть всегда (required),
//! вложенность, форматы строк (date, date-time, email, uuid, …), неотрицательные
//! числа, короткие списки повторяющихся значений (enum). Полученную схему
//! можно сразу использовать в `validate`.

use crate::node::{Child, ValueKind, View};
use crate::validate::check_format;
use crate::{tr, CKind, ContainerInfo};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug)]
pub struct Cancelled;

/// Сколько разных значений ещё считаем перечислением.
const ENUM_MAX: usize = 12;
/// Значения длиннее — уже не перечисление.
const ENUM_LEN: usize = 48;
/// Объект с бо́льшим числом разных ключей — словарь (ключи-данные).
const MAP_KEYS: usize = 300;
const CHUNK: usize = 1000;
const FORMATS: [&str; 8] = ["date-time", "date", "time", "email", "uuid", "ipv4", "ipv6", "uri"];

/// Сводка по строковым значениям одного места.
#[derive(Default)]
struct Strs {
    n: u64,
    empty: u64,
    /// Разные значения (None — их слишком много или они длинные).
    values: Option<BTreeMap<String, u64>>,
    /// Каким форматам подходят все значения (бит на FORMATS / XML_TYPES).
    fmt: u32,
    started: bool,
}

impl Strs {
    fn new() -> Self {
        Strs { values: Some(BTreeMap::new()), ..Default::default() }
    }

    /// Нужно ли разбирать значение (или достаточно знать, пустое ли оно).
    fn wants_text(&self) -> bool {
        self.values.is_some() || self.fmt != 0 || !self.started
    }

    fn add(&mut self, s: &str, classify: &dyn Fn(&str) -> u32) {
        self.n += 1;
        if s.is_empty() {
            self.empty += 1;
        }
        let m = classify(s);
        self.fmt = if self.started { self.fmt & m } else { m };
        self.started = true;
        if let Some(vals) = &mut self.values {
            if s.chars().count() > ENUM_LEN || s.chars().any(|c| c.is_control()) {
                self.values = None;
            } else {
                *vals.entry(s.to_string()).or_insert(0) += 1;
                if vals.len() > ENUM_MAX {
                    self.values = None;
                }
            }
        }
    }

    fn add_unknown(&mut self, empty: bool) {
        self.n += 1;
        if empty {
            self.empty += 1;
        }
        self.values = None;
        self.fmt = 0;
        self.started = true;
    }

    /// Перечисление: мало разных значений, и они повторяются.
    fn enumeration(&self) -> Option<Vec<&String>> {
        let vals = self.values.as_ref()?;
        // одно и то же значение везде — это скорее совпадение, чем перечисление
        if vals.len() < 2 {
            return None;
        }
        if self.n < 2 * vals.len() as u64 || vals.len() > ENUM_MAX {
            return None;
        }
        Some(vals.keys().collect())
    }
}

fn json_formats(s: &str) -> u32 {
    let mut m = 0;
    for (i, f) in FORMATS.iter().enumerate() {
        if check_format(f, s) == Some(true) {
            m |= 1 << i;
        }
    }
    m
}

// ---------- JSON ----------

#[derive(Default)]
struct JShape {
    seen: u64,
    null: u64,
    boolean: u64,
    int: u64,
    num: u64,
    min: f64,
    max: f64,
    strs: Option<Strs>,
    obj: Option<Box<JObj>>,
    arr: Option<Box<JArr>>,
}

#[derive(Default)]
struct JObj {
    n: u64,
    props: Vec<(String, JShape)>,
    idx: HashMap<String, usize>,
    /// Ключи сверх MAP_KEYS (словарь): общая схема значений.
    extra: Option<Box<JShape>>,
    min_props: u64,
}

#[derive(Default)]
struct JArr {
    n: u64,
    min: u64,
    max: u64,
    items: JShape,
}

struct Walker<'a, 'p> {
    v: View<'a>,
    steps: u64,
    progress: &'p mut dyn FnMut(u64, u64) -> bool,
}

impl Walker<'_, '_> {
    fn tick(&mut self, pos: u64) -> Result<(), Cancelled> {
        self.steps += 1;
        if self.steps % 1024 == 0 && !(self.progress)(pos, self.v.data.len() as u64) {
            return Err(Cancelled);
        }
        Ok(())
    }

    fn light(&self, ch: &Child, kind: CKind) -> ContainerInfo {
        if self.v.idx.big_at(ch.value.start).is_some() {
            return self.v.container(ch.value.start);
        }
        ContainerInfo { start: ch.value.start, end: ch.value.end, kind, child_count: u64::MAX, truncated: false }
    }

    fn for_children(&mut self, c: &ContainerInfo, f: &mut dyn FnMut(&mut Self, &Child) -> Result<(), Cancelled>) -> Result<u64, Cancelled> {
        let mut from = 0;
        let mut n = 0;
        while from < c.child_count {
            let list = self.v.children(c, from, CHUNK);
            for ch in &list {
                f(self, ch)?;
            }
            n += list.len() as u64;
            if list.len() < CHUNK {
                break;
            }
            from += list.len() as u64;
        }
        Ok(n)
    }

    fn json(&mut self, s: &mut JShape, ch: &Child) -> Result<(), Cancelled> {
        self.tick(ch.value.start)?;
        s.seen += 1;
        match ch.kind {
            ValueKind::Null => s.null += 1,
            ValueKind::Bool => s.boolean += 1,
            ValueKind::Number => {
                let raw = self.v.raw(ch.value);
                let int = !raw.iter().any(|b| matches!(b, b'.' | b'e' | b'E'));
                let x: f64 = std::str::from_utf8(raw).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0);
                if s.int + s.num == 0 {
                    s.min = x;
                    s.max = x;
                } else {
                    s.min = s.min.min(x);
                    s.max = s.max.max(x);
                }
                if int {
                    s.int += 1;
                } else {
                    s.num += 1;
                }
            }
            ValueKind::String => {
                let st = s.strs.get_or_insert_with(Strs::new);
                if st.wants_text() {
                    let (t, cut) = self.v.string_value(ch.value, ENUM_LEN.max(64) * 4);
                    if cut {
                        // длинная строка: не перечисление и не формат (кроме uri — тоже нет)
                        st.add_unknown(false);
                    } else {
                        st.add(&t, &json_formats);
                    }
                } else {
                    st.add_unknown(ch.value.len() <= 2);
                }
            }
            ValueKind::Object => {
                let c = self.light(ch, CKind::Object);
                let mut o = s.obj.take().unwrap_or_default();
                o.n += 1;
                let mut keys = 0u64;
                self.for_children(&c, &mut |w, k| {
                    keys += 1;
                    let name = k.key.map(|sp| w.v.string_value(sp, 1000).0).unwrap_or_default();
                    match o.idx.get(&name).copied() {
                        Some(i) => w.json(&mut o.props[i].1, k),
                        None if o.props.len() < MAP_KEYS && o.extra.is_none() => {
                            let i = o.props.len();
                            o.idx.insert(name.clone(), i);
                            o.props.push((name, JShape::default()));
                            w.json(&mut o.props[i].1, k)
                        }
                        None => {
                            let e = o.extra.get_or_insert_with(Default::default);
                            w.json(e, k)
                        }
                    }
                })?;
                o.min_props = if o.n == 1 { keys } else { o.min_props.min(keys) };
                s.obj = Some(o);
            }
            ValueKind::Array => {
                let c = self.light(ch, CKind::Array);
                let mut a = s.arr.take().unwrap_or_default();
                let mut items = std::mem::take(&mut a.items);
                let n = self.for_children(&c, &mut |w, k| w.json(&mut items, k))?;
                a.items = items;
                if a.n == 0 {
                    a.min = n;
                    a.max = n;
                } else {
                    a.min = a.min.min(n);
                    a.max = a.max.max(n);
                }
                a.n += 1;
                s.arr = Some(a);
            }
            _ => {}
        }
        Ok(())
    }
}

/// Маленькое JSON-дерево с порядком ключей (для красивого вывода).
enum J {
    Obj(Vec<(String, J)>),
    Arr(Vec<J>),
    Str(String),
    Num(String),
    Bool(bool),
}

fn jstr(s: &str) -> J {
    J::Str(s.to_string())
}

fn write_j(j: &J, ind: usize, out: &mut String) {
    let pad = |n: usize| "  ".repeat(n);
    match j {
        J::Str(s) => out.push_str(&serde_json::to_string(s).unwrap()),
        J::Num(n) => out.push_str(n),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Arr(a) => {
            // короткие массивы скаляров — в одну строку
            if a.iter().all(|x| !matches!(x, J::Obj(_) | J::Arr(_))) {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_j(x, ind, out);
                }
                out.push(']');
                return;
            }
            out.push_str("[\n");
            for (i, x) in a.iter().enumerate() {
                out.push_str(&pad(ind + 1));
                write_j(x, ind + 1, out);
                out.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(ind));
            out.push(']');
        }
        J::Obj(m) => {
            if m.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (k, x)) in m.iter().enumerate() {
                out.push_str(&pad(ind + 1));
                out.push_str(&serde_json::to_string(k).unwrap());
                out.push_str(": ");
                write_j(x, ind + 1, out);
                out.push_str(if i + 1 < m.len() { ",\n" } else { "\n" });
            }
            out.push_str(&pad(ind));
            out.push('}');
        }
    }
}

fn shape_schema(s: &JShape) -> J {
    let mut m: Vec<(String, J)> = Vec::new();
    let mut types: Vec<&str> = Vec::new();
    if s.obj.is_some() {
        types.push("object");
    }
    if s.arr.is_some() {
        types.push("array");
    }
    if s.strs.is_some() {
        types.push("string");
    }
    if s.num > 0 {
        types.push("number");
    } else if s.int > 0 {
        types.push("integer");
    }
    if s.boolean > 0 {
        types.push("boolean");
    }
    if s.null > 0 {
        types.push("null");
    }
    match types.len() {
        0 => return J::Obj(Vec::new()), // значений не было (пустые массивы) — любое
        1 => m.push(("type".into(), jstr(types[0]))),
        _ => m.push(("type".into(), J::Arr(types.iter().map(|t| jstr(t)).collect()))),
    }
    if let Some(st) = &s.strs {
        let only_strings = s.obj.is_none() && s.arr.is_none() && s.int + s.num + s.boolean == 0;
        let enumerated = only_strings && s.null == 0 && st.enumeration().is_some();
        if enumerated {
            let vals = st.enumeration().unwrap();
            m.push(("enum".into(), J::Arr(vals.into_iter().map(|v| jstr(v)).collect())));
        } else {
            if let Some(i) = (0..FORMATS.len()).find(|i| st.fmt & (1 << i) != 0) {
                m.push(("format".into(), jstr(FORMATS[i])));
            }
            if st.empty == 0 && st.n > 0 {
                m.push(("minLength".into(), J::Num("1".into())));
            }
        }
    }
    if s.int + s.num > 0 && s.min >= 0.0 {
        m.push(("minimum".into(), J::Num("0".into())));
    }
    if let Some(a) = &s.arr {
        if a.items.seen > 0 {
            m.push(("items".into(), shape_schema(&a.items)));
        }
        if a.min > 0 {
            // пустых массивов не было
            m.push(("minItems".into(), J::Num("1".into())));
        }
    }
    if let Some(o) = &s.obj {
        if !o.props.is_empty() {
            let props = o.props.iter().map(|(k, p)| (k.clone(), shape_schema(p))).collect();
            m.push(("properties".into(), J::Obj(props)));
            let req: Vec<J> = o.props.iter().filter(|(_, p)| p.seen == o.n).map(|(k, _)| jstr(k)).collect();
            if !req.is_empty() {
                m.push(("required".into(), J::Arr(req)));
            }
        }
        match &o.extra {
            Some(e) => m.push(("additionalProperties".into(), shape_schema(e))),
            None => m.push(("additionalProperties".into(), J::Bool(false))),
        }
    }
    J::Obj(m)
}

/// JSON Schema (draft 2020-12) по JSON/NDJSON-документу.
pub fn json_schema(v: &View, title: &str, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<String, Cancelled> {
    let mut w = Walker { v: *v, steps: 0, progress };
    let root = v.root();
    let mut shape = JShape::default();
    let mut lines = 0u64;
    let roots = w.for_children(&root, &mut |w, ch| {
        lines += 1;
        w.json(&mut shape, ch)
    })?;
    let mut top: Vec<(String, J)> = vec![
        ("$schema".into(), jstr("https://json-schema.org/draft/2020-12/schema")),
        ("title".into(), jstr(title)),
    ];
    let desc = if roots > 1 {
        tr!(
            "Створено JView за {roots} рядками NDJSON; схема описує один рядок",
            "Создано JView по {roots} строкам NDJSON; схема описывает одну строку",
            "Generated by JView from {roots} NDJSON lines; the schema describes one line"
        )
    } else {
        tr!("Створено JView за вмістом файлу", "Создано JView по содержимому файла", "Generated by JView from the file contents")
    };
    top.push(("description".into(), J::Str(desc)));
    if let J::Obj(body) = shape_schema(&shape) {
        top.extend(body);
    }
    let mut out = String::new();
    write_j(&J::Obj(top), 0, &mut out);
    out.push('\n');
    (w.progress)(v.data.len() as u64, v.data.len() as u64);
    Ok(out)
}

// ---------- XML ----------

/// Встроенные типы XSD, которые угадываем (в порядке предпочтения).
const XML_TYPES: [&str; 7] = ["boolean", "integer", "decimal", "date", "dateTime", "time", "anyURI"];

fn xml_types(s: &str) -> u32 {
    let t = s.trim();
    let mut m = 0;
    if t == "true" || t == "false" {
        m |= 1;
    }
    let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    let sign = t.strip_prefix(['-', '+']).unwrap_or(t);
    // 03077 — это код (почтовый индекс), а не число
    let lead0 = sign.len() > 1 && sign.starts_with('0') && !sign.starts_with("0.");
    if lead0 {
    } else if digits(sign) {
        m |= 2 | 4;
    } else if let Some((a, b)) = sign.split_once('.') {
        if (digits(a) || a.is_empty()) && digits(b) {
            m |= 4;
        }
    }
    if check_format("date", t) == Some(true) {
        m |= 8;
    }
    if check_format("date-time", t) == Some(true) && t.contains('T') {
        m |= 16;
    }
    if check_format("time", t) == Some(true) {
        m |= 32;
    }
    if t.contains("://") && check_format("uri", t) == Some(true) {
        m |= 64;
    }
    m
}

#[derive(Default)]
struct XElem {
    n: u64,
    attrs: Vec<(String, u64, Strs)>,
    kids: Vec<(String, XKid)>,
    /// Текст элементов без дочерних элементов.
    text: Strs,
    /// Был ли где-то текст рядом с дочерними элементами (mixed).
    mixed: bool,
    /// Порядок детей не всегда один и тот же — нужен choice.
    unordered: bool,
}

#[derive(Default)]
struct XKid {
    el: XElem,
    /// В скольких родителях встречался, минимум и максимум раз подряд.
    parents: u64,
    min: u64,
    max: u64,
}

fn local(n: &str) -> &str {
    n.rsplit(':').next().unwrap_or(n)
}

impl Walker<'_, '_> {
    fn xml(&mut self, e: &mut XElem, ch: &Child) -> Result<(), Cancelled> {
        self.tick(ch.value.start)?;
        if e.n == 0 {
            e.text = Strs::new();
        }
        e.n += 1;
        let c = self.light(ch, CKind::Element);
        let mut text = String::new();
        let mut has_text = false;
        // сколько раз подряд встретился каждый дочерний элемент (по именам)
        let mut counts: Vec<(String, u64)> = Vec::new();
        let mut seen_attrs: Vec<usize> = Vec::new();
        self.for_children(&c, &mut |w, k| {
            match k.kind {
                ValueKind::Attribute => {
                    let full = crate::xml::name_text(&w.v, k);
                    if full == "xmlns" || full.starts_with("xmlns:") || full.starts_with("xsi:") {
                        return Ok(());
                    }
                    let name = local(&full).to_string();
                    let i = match e.attrs.iter().position(|a| a.0 == name) {
                        Some(i) => i,
                        None => {
                            e.attrs.push((name, 0, Strs::new()));
                            e.attrs.len() - 1
                        }
                    };
                    if !seen_attrs.contains(&i) {
                        seen_attrs.push(i);
                        e.attrs[i].1 += 1;
                    }
                    let st = &mut e.attrs[i].2;
                    if st.wants_text() {
                        let (t, _) = crate::xml::node_text(&w.v, k, 200);
                        st.add(&t, &xml_types);
                    } else {
                        st.add_unknown(k.value.len() <= 2);
                    }
                }
                ValueKind::Text | ValueKind::CData => {
                    if text.len() < 4096 {
                        text.push_str(&crate::xml::node_text(&w.v, k, 4096).0);
                    }
                    if !text.trim().is_empty() {
                        has_text = true;
                    }
                }
                ValueKind::Element => {
                    let name = local(&crate::xml::name_text(&w.v, k)).to_string();
                    let same = counts.last().is_some_and(|(n, _)| *n == name);
                    if same {
                        counts.last_mut().unwrap().1 += 1;
                    } else {
                        let prev = counts.last().and_then(|(n, _)| e.kids.iter().position(|x| x.0 == *n));
                        let pos = match e.kids.iter().position(|x| x.0 == name) {
                            Some(p) => {
                                // имя уже было в этом родителе не подряд или идёт раньше предыдущего — порядок свободный
                                if counts.iter().any(|(n, _)| *n == name) || prev.is_some_and(|q| p < q) {
                                    e.unordered = true;
                                }
                                p
                            }
                            None => {
                                // новое имя ставим сразу после предыдущего соседа
                                let p = prev.map_or(0, |q| q + 1);
                                e.kids.insert(p, (name.clone(), XKid::default()));
                                p
                            }
                        };
                        let _ = pos;
                        counts.push((name.clone(), 1));
                    }
                    let i = e.kids.iter().position(|x| x.0 == name).unwrap();
                    w.xml(&mut e.kids[i].1.el, k)?;
                }
                _ => {}
            }
            Ok(())
        })?;
        for (kn, kid) in e.kids.iter_mut() {
            let n: u64 = counts.iter().filter(|(j, _)| j == kn).map(|(_, c)| c).sum();
            if n > 0 {
                if kid.parents == 0 {
                    kid.min = n;
                    kid.max = n;
                } else {
                    kid.min = kid.min.min(n);
                    kid.max = kid.max.max(n);
                }
                kid.parents += 1;
            }
        }
        if counts.is_empty() {
            let t = text.trim();
            if e.text.wants_text() {
                e.text.add(t, &xml_types);
            } else {
                e.text.add_unknown(t.is_empty());
            }
        } else if has_text {
            e.mixed = true;
        }
        Ok(())
    }
}

fn xesc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// Тип простого значения: xs:… или перечисление (тогда None и пишется simpleType).
fn simple_type(st: &Strs) -> &'static str {
    if st.n == 0 || st.empty > 0 {
        return "xs:string";
    }
    match (0..XML_TYPES.len()).find(|i| st.fmt & (1 << i) != 0) {
        Some(0) => "xs:boolean",
        Some(1) => "xs:integer",
        Some(2) => "xs:decimal",
        Some(3) => "xs:date",
        Some(4) => "xs:dateTime",
        Some(5) => "xs:time",
        Some(6) => "xs:anyURI",
        _ => "xs:string",
    }
}

fn is_enum(st: &Strs) -> bool {
    simple_type(st) == "xs:string" && st.empty == 0 && st.enumeration().is_some()
}

fn enum_type(st: &Strs, ind: &str, out: &mut String) {
    out.push_str(&format!("{ind}<xs:simpleType>\n{ind}  <xs:restriction base=\"xs:string\">\n"));
    for v in st.enumeration().unwrap_or_default() {
        out.push_str(&format!("{ind}    <xs:enumeration value=\"{}\"/>\n", xesc(v)));
    }
    out.push_str(&format!("{ind}  </xs:restriction>\n{ind}</xs:simpleType>\n"));
}

fn write_attrs(e: &XElem, ind: &str, out: &mut String) {
    for (name, seen, st) in &e.attrs {
        let req = if *seen == e.n { " use=\"required\"" } else { "" };
        if is_enum(st) {
            out.push_str(&format!("{ind}<xs:attribute name=\"{}\"{req}>\n", xesc(name)));
            enum_type(st, &format!("{ind}  "), out);
            out.push_str(&format!("{ind}</xs:attribute>\n"));
        } else {
            out.push_str(&format!("{ind}<xs:attribute name=\"{}\" type=\"{}\"{req}/>\n", xesc(name), simple_type(st)));
        }
    }
}

/// `<xs:element …>` с вложенным типом. `occurs` — атрибуты minOccurs/maxOccurs.
fn write_element(name: &str, e: &XElem, occurs: &str, depth: usize, out: &mut String) {
    let ind = "  ".repeat(depth);
    let n = xesc(name);
    if e.kids.is_empty() && e.attrs.is_empty() {
        if is_enum(&e.text) {
            out.push_str(&format!("{ind}<xs:element name=\"{n}\"{occurs}>\n"));
            enum_type(&e.text, &format!("{ind}  "), out);
            out.push_str(&format!("{ind}</xs:element>\n"));
        } else {
            out.push_str(&format!("{ind}<xs:element name=\"{n}\" type=\"{}\"{occurs}/>\n", simple_type(&e.text)));
        }
        return;
    }
    out.push_str(&format!("{ind}<xs:element name=\"{n}\"{occurs}>\n"));
    if e.kids.is_empty() {
        // текст + атрибуты
        let base = simple_type(&e.text);
        let empty = e.text.n == e.text.empty;
        if empty {
            out.push_str(&format!("{ind}  <xs:complexType>\n"));
            write_attrs(e, &format!("{ind}    "), out);
            out.push_str(&format!("{ind}  </xs:complexType>\n"));
        } else {
            out.push_str(&format!("{ind}  <xs:complexType>\n{ind}    <xs:simpleContent>\n{ind}      <xs:extension base=\"{base}\">\n"));
            write_attrs(e, &format!("{ind}        "), out);
            out.push_str(&format!("{ind}      </xs:extension>\n{ind}    </xs:simpleContent>\n{ind}  </xs:complexType>\n"));
        }
    } else {
        let mixed = if e.mixed { " mixed=\"true\"" } else { "" };
        out.push_str(&format!("{ind}  <xs:complexType{mixed}>\n"));
        if e.unordered {
            out.push_str(&format!("{ind}    <xs:choice minOccurs=\"0\" maxOccurs=\"unbounded\">\n"));
            for (kn, k) in &e.kids {
                write_element(kn, &k.el, "", depth + 3, out);
            }
            out.push_str(&format!("{ind}    </xs:choice>\n"));
        } else {
            out.push_str(&format!("{ind}    <xs:sequence>\n"));
            for (kn, k) in &e.kids {
                let min = if k.parents < e.n { 0 } else { 1 };
                let mut occ = String::new();
                if min != 1 {
                    occ.push_str(&format!(" minOccurs=\"{min}\""));
                }
                if k.max > 1 {
                    occ.push_str(" maxOccurs=\"unbounded\"");
                }
                write_element(kn, &k.el, &occ, depth + 3, out);
            }
            out.push_str(&format!("{ind}    </xs:sequence>\n"));
        }
        write_attrs(e, &format!("{ind}    "), out);
        out.push_str(&format!("{ind}  </xs:complexType>\n"));
    }
    out.push_str(&format!("{ind}</xs:element>\n"));
}

/// XSD по XML-документу (вложенные анонимные типы, как устроены данные).
pub fn xsd(v: &View, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<String, Cancelled> {
    let mut w = Walker { v: *v, steps: 0, progress };
    let root = v.root();
    let top = v.children(&root, 0, root.child_count.min(10_000) as usize);
    let Some(el) = top.iter().find(|c| c.kind == ValueKind::Element) else {
        return Ok(String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\"/>\n"));
    };
    let name = local(&crate::xml::name_text(v, el)).to_string();
    // пространство имён по умолчанию корня -> targetNamespace
    let c = w.light(el, CKind::Element);
    let ns = v
        .children(&c, 0, 64)
        .iter()
        .take_while(|a| a.kind == ValueKind::Attribute)
        .find(|a| crate::xml::name_text(v, a) == "xmlns")
        .map(|a| crate::xml::node_text(v, a, 1000).0);
    let mut e = XElem::default();
    w.xml(&mut e, el)?;
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let comment = tr!("Створено JView за вмістом файлу", "Создано JView по содержимому файла", "Generated by JView from the file contents");
    out.push_str(&format!("<!-- {} -->\n", comment.replace("--", "—")));
    match &ns {
        Some(ns) => out.push_str(&format!(
            "<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\" targetNamespace=\"{0}\" xmlns=\"{0}\" elementFormDefault=\"qualified\">\n",
            xesc(ns)
        )),
        None => out.push_str("<xs:schema xmlns:xs=\"http://www.w3.org/2001/XMLSchema\">\n"),
    }
    write_element(&name, &e, "", 1, &mut out);
    out.push_str("</xs:schema>\n");
    (w.progress)(v.data.len() as u64, v.data.len() as u64);
    Ok(out)
}

/// Схема по документу: XSD для XML, JSON Schema для JSON. `title` — имя файла.
pub fn infer(v: &View, title: &str, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<String, Cancelled> {
    if v.idx.xml {
        xsd(v, progress)
    } else {
        json_schema(v, title, progress)
    }
}

/// Имя файла для схемы: data.json -> data.schema.json, data.xml -> data.xsd.
pub fn suggested_name(source: &str, xml: bool) -> String {
    let base = source.rsplit(['/', '\\']).next().unwrap_or(source);
    let mut stem = base;
    for ext in [".gz", ".zip"] {
        if stem.to_ascii_lowercase().ends_with(ext) {
            stem = &stem[..stem.len() - ext.len()];
        }
    }
    let stem = match stem.rfind('.') {
        Some(i) if i > 0 => &stem[..i],
        _ => stem,
    };
    let stem = if stem.is_empty() { "schema" } else { stem };
    if xml { format!("{stem}.xsd") } else { format!("{stem}.schema.json") }
}
