//! Конвертация между форматами при сохранении: JSON → YAML, JSON → XML,
//! XML → JSON, XML → YAML. Работает потоком по дереву документа (файлы в
//! гигабайты не загружаются в память).
//!
//! XML ↔ JSON по распространённому соглашению: элемент — объект, атрибуты —
//! ключи `@имя`, текст рядом с элементами — `#text`, повторяющиеся элементы —
//! массив, элемент только с текстом — строка, пустой — null.

use crate::index::CKind;
use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::outline::Node;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Json,
    Yaml,
    Xml,
}

impl Target {
    pub fn ext(self) -> &'static str {
        match self {
            Target::Json => ".json",
            Target::Yaml => ".yaml",
            Target::Xml => ".xml",
        }
    }

    /// По расширению имени файла (`out.yml` → YAML).
    pub fn from_name(name: &str) -> Option<Target> {
        let n = name.to_ascii_lowercase();
        if n.ends_with(".yaml") || n.ends_with(".yml") {
            Some(Target::Yaml)
        } else if n.ends_with(".xml") {
            Some(Target::Xml)
        } else if n.ends_with(".json") || n.ends_with(".jsonl") || n.ends_with(".ndjson") {
            Some(Target::Json)
        } else {
            None
        }
    }
}

/// Значение-скаляр.
pub enum Scalar<'a> {
    Str(&'a str),
    /// Число в записи JSON.
    Num(&'a str),
    Bool(bool),
    Null,
}

/// Получатель событий: объекты, массивы, скаляры.
trait Emit {
    fn start_map(&mut self, len: u64) -> io::Result<()>;
    fn key(&mut self, k: &str) -> io::Result<()>;
    fn end_map(&mut self) -> io::Result<()>;
    fn start_seq(&mut self, len: u64) -> io::Result<()>;
    fn end_seq(&mut self) -> io::Result<()>;
    fn scalar(&mut self, s: Scalar) -> io::Result<()>;
    /// Следующее значение верхнего уровня (NDJSON, несколько документов YAML).
    fn next_document(&mut self) -> io::Result<()>;
    /// Несколько значений верхнего уровня писать массивом (у XML один корень).
    fn multi_root_as_seq(&self) -> bool {
        false
    }
    fn finish(&mut self) -> io::Result<()>;
}

const BATCH: usize = 4096;

/// Ход работы: смещение в файле → progress. Ошибка «отменено» при отмене.
struct Walk<'p> {
    origin: u64,
    total: u64,
    progress: &'p mut dyn FnMut(u64, u64) -> bool,
    last: u64,
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

impl Walk<'_> {
    fn at(&mut self, off: u64) -> io::Result<()> {
        let d = off.saturating_sub(self.origin);
        if d >= self.last + (1 << 20) || d < self.last {
            self.last = d;
            if !(self.progress)(d.min(self.total), self.total) {
                return Err(cancelled());
            }
        }
        Ok(())
    }
}

// ---------- чтение JSON ----------

fn json_value(v: &View, ch: &Child, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    match ch.kind {
        ValueKind::Object | ValueKind::Array => {
            let c = v.container(ch.value.start);
            json_container(v, &c, 0, c.child_count, out, walk)
        }
        ValueKind::String => {
            let (s, _) = v.string_value(ch.value, usize::MAX);
            out.scalar(Scalar::Str(&s))
        }
        ValueKind::Number => out.scalar(Scalar::Num(std::str::from_utf8(v.raw(ch.value)).unwrap_or("0"))),
        ValueKind::Bool => out.scalar(Scalar::Bool(v.raw(ch.value).first() == Some(&b't'))),
        _ => out.scalar(Scalar::Null),
    }
}

/// Дети [from, to) контейнера JSON: объект — ключи, массив — элементы.
fn json_container(v: &View, c: &ContainerInfo, from: u64, to: u64, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    let map = c.kind == CKind::Object;
    if map { out.start_map(to - from)? } else { out.start_seq(to - from)? }
    let mut i = from;
    while i < to {
        let kids = v.children(c, i, ((to - i) as usize).min(BATCH));
        if kids.is_empty() {
            break;
        }
        for ch in &kids {
            walk.at(ch.value.start)?;
            if map {
                out.key(&v.key_text(ch).unwrap_or_default())?;
            }
            json_value(v, ch, out, walk)?;
        }
        i = kids.last().unwrap().index + 1;
    }
    if map { out.end_map() } else { out.end_seq() }
}

// ---------- чтение XML ----------

fn xml_text(v: &View, ch: &Child) -> String {
    crate::xml::node_text(v, ch, usize::MAX).0
}

/// Все дети элемента порциями.
fn each_child(v: &View, c: &ContainerInfo, f: &mut dyn FnMut(&Child) -> io::Result<()>) -> io::Result<()> {
    let mut i = 0;
    loop {
        let kids = v.children(c, i, BATCH);
        if kids.is_empty() {
            return Ok(());
        }
        for ch in &kids {
            f(ch)?;
        }
        i = kids.last().unwrap().index + 1;
    }
}

fn xml_element(v: &View, ch: &Child, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    walk.at(ch.value.start)?;
    let c = v.container(ch.value.start);
    // первый проход: атрибуты, имена дочерних элементов (в порядке появления), текст
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut names: Vec<(String, u64)> = Vec::new();
    let mut pos: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut text = String::new();
    each_child(v, &c, &mut |k| {
        match k.kind {
            ValueKind::Attribute => attrs.push((format!("@{}", v.key_text(k).unwrap_or_default()), xml_text(v, k))),
            ValueKind::Element => {
                let n = v.key_text(k).unwrap_or_default();
                match pos.get(&n) {
                    Some(&p) => names[p].1 += 1,
                    None => {
                        pos.insert(n.clone(), names.len());
                        names.push((n, 1));
                    }
                }
            }
            ValueKind::Text | ValueKind::CData => text.push_str(&xml_text(v, k)),
            _ => {}
        }
        Ok(())
    })?;
    let text = text.trim();
    if attrs.is_empty() && names.is_empty() {
        return if text.is_empty() { out.scalar(Scalar::Null) } else { out.scalar(Scalar::Str(text)) };
    }
    let len = attrs.len() as u64 + names.len() as u64 + u64::from(!text.is_empty());
    out.start_map(len)?;
    for (k, val) in &attrs {
        out.key(k)?;
        out.scalar(Scalar::Str(val))?;
    }
    for (name, count) in &names {
        out.key(name)?;
        if *count > 1 {
            out.start_seq(*count)?;
        }
        // каждый раз проходим детей и берём элементы с этим именем
        let mut left = *count;
        each_child(v, &c, &mut |k| {
            if left > 0 && k.kind == ValueKind::Element && v.key_text(k).as_deref() == Some(name.as_str()) {
                left -= 1;
                xml_element(v, k, out, walk)?;
            }
            Ok(())
        })?;
        if *count > 1 {
            out.end_seq()?;
        }
    }
    if !text.is_empty() {
        out.key("#text")?;
        out.scalar(Scalar::Str(text))?;
    }
    out.end_map()
}

/// Узел XML: элемент — объектом `{имя: …}`, атрибут/текст — строкой.
fn xml_node(v: &View, ch: &Child, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    match ch.kind {
        ValueKind::Element => {
            out.start_map(1)?;
            out.key(&v.key_text(ch).unwrap_or_default())?;
            xml_element(v, ch, out, walk)?;
            out.end_map()
        }
        _ => out.scalar(Scalar::Str(&xml_text(v, ch))),
    }
}

// ---------- обход документа / узла ----------

fn walk_document(v: &View, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    let r = v.root();
    let as_seq = out.multi_root_as_seq() && !v.idx.xml && r.child_count > 1;
    if as_seq {
        out.start_seq(r.child_count)?;
    }
    let mut first = true;
    let mut i = 0;
    while i < r.child_count {
        let kids = v.children(&r, i, BATCH);
        if kids.is_empty() {
            break;
        }
        for ch in &kids {
            if v.idx.xml && ch.kind != ValueKind::Element {
                continue; // объявление, комментарии
            }
            if !first && !as_seq {
                out.next_document()?;
            }
            first = false;
            if v.idx.xml { xml_node(v, ch, out, walk)? } else { json_value(v, ch, out, walk)? }
        }
        i = kids.last().unwrap().index + 1;
    }
    if first {
        out.scalar(Scalar::Null)?;
    }
    if as_seq {
        out.end_seq()?;
    }
    Ok(())
}

fn walk_node(v: &View, n: &Node, out: &mut dyn Emit, walk: &mut Walk) -> io::Result<()> {
    match n {
        Node::Value { child, .. } => {
            if v.idx.xml { xml_node(v, child, out, walk) } else { json_value(v, child, out, walk) }
        }
        Node::Group { container, from, to } => {
            if !v.idx.xml && container.kind != CKind::Document {
                return json_container(v, container, *from, *to, out, walk);
            }
            // диапазон строк NDJSON или элементов XML — массивом
            let kids = v.children(container, *from, (to - from) as usize);
            let kids: Vec<&Child> = kids.iter().filter(|k| !v.idx.xml || k.kind == ValueKind::Element).collect();
            out.start_seq(kids.len() as u64)?;
            for k in kids {
                if v.idx.xml { xml_node(v, k, out, walk)? } else { json_value(v, k, out, walk)? }
            }
            out.end_seq()
        }
    }
}

/// Сохранить документ (`node = None`) или узел в другом формате.
/// Ok(true) — готово, Ok(false) — отменено.
pub fn convert(v: &View, node: Option<&Node>, target: Target, w: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<bool> {
    let (origin, total) = match node {
        Some(n) => crate::export::node_span(v, n).map_or((0, 1), |s| (s.start, s.len().max(1))),
        None => (0, v.idx.limit.max(1)),
    };
    let mut walk = Walk { origin, total, progress, last: 0 };
    let mut bw = io::BufWriter::with_capacity(1 << 20, w);
    let r = {
        let mut out: Box<dyn Emit + '_> = match target {
            Target::Json => Box::new(JsonEmit::new(&mut bw)),
            Target::Yaml => Box::new(YamlEmit::new(&mut bw)),
            Target::Xml => Box::new(XmlEmit::new(&mut bw)),
        };
        let r = match node {
            Some(n) => walk_node(v, n, out.as_mut(), &mut walk),
            None => walk_document(v, out.as_mut(), &mut walk),
        };
        r.and_then(|_| out.finish())
    };
    match r {
        Ok(()) => {
            bw.flush()?;
            (walk.progress)(total, total);
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(false),
        Err(e) => Err(e),
    }
}

// ---------- запись JSON ----------

struct JsonEmit<'w> {
    w: &'w mut dyn Write,
    /// (объект?, сколько элементов уже записано)
    stack: Vec<(bool, u64)>,
    after_key: bool,
}

impl<'w> JsonEmit<'w> {
    fn new(w: &'w mut dyn Write) -> Self {
        JsonEmit { w, stack: Vec::new(), after_key: false }
    }

    fn nl(&mut self, depth: usize) -> io::Result<()> {
        self.w.write_all(b"\n")?;
        for _ in 0..depth {
            self.w.write_all(b"  ")?;
        }
        Ok(())
    }

    /// Разделитель перед новым значением.
    fn before(&mut self) -> io::Result<()> {
        if self.after_key {
            self.after_key = false;
            return Ok(());
        }
        let depth = self.stack.len();
        if let Some(top) = self.stack.last_mut() {
            let first = top.1 == 0;
            top.1 += 1;
            if !first {
                self.w.write_all(b",")?;
            }
            self.nl(depth)?;
        }
        Ok(())
    }

    fn close(&mut self, b: &[u8]) -> io::Result<()> {
        let (_, n) = self.stack.pop().unwrap_or((false, 0));
        if n > 0 {
            let d = self.stack.len();
            self.nl(d)?;
        }
        self.w.write_all(b)
    }
}

impl Emit for JsonEmit<'_> {
    fn start_map(&mut self, _len: u64) -> io::Result<()> {
        self.before()?;
        self.stack.push((true, 0));
        self.w.write_all(b"{")
    }
    fn key(&mut self, k: &str) -> io::Result<()> {
        self.before()?;
        self.w.write_all(serde_json::to_string(k).unwrap().as_bytes())?;
        self.w.write_all(b": ")?;
        self.after_key = true;
        Ok(())
    }
    fn end_map(&mut self) -> io::Result<()> {
        self.close(b"}")
    }
    fn start_seq(&mut self, _len: u64) -> io::Result<()> {
        self.before()?;
        self.stack.push((false, 0));
        self.w.write_all(b"[")
    }
    fn end_seq(&mut self) -> io::Result<()> {
        self.close(b"]")
    }
    fn scalar(&mut self, s: Scalar) -> io::Result<()> {
        self.before()?;
        match s {
            Scalar::Str(t) => self.w.write_all(serde_json::to_string(t).unwrap().as_bytes()),
            Scalar::Num(n) => self.w.write_all(n.as_bytes()),
            Scalar::Bool(b) => self.w.write_all(if b { b"true" } else { b"false" }),
            Scalar::Null => self.w.write_all(b"null"),
        }
    }
    fn next_document(&mut self) -> io::Result<()> {
        self.w.write_all(b"\n")
    }
    fn finish(&mut self) -> io::Result<()> {
        self.w.write_all(b"\n")
    }
}

// ---------- запись YAML ----------

/// Строка YAML: без кавычек, если это безопасно, иначе в двойных кавычках
/// (строка JSON — правильная строка YAML в двойных кавычках).
pub fn yaml_str(s: &str) -> String {
    let plain = !s.is_empty()
        && !s.starts_with(|c: char| c.is_whitespace() || "-?:,[]{}#&*!|>'\"%@`~".contains(c))
        && !s.ends_with(|c: char| c.is_whitespace() || c == ':')
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.chars().any(|c| c.is_control() || c == '\u{feff}')
        && !matches!(
            s.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n" | "null" | "~" | ".inf" | "-.inf" | "+.inf" | ".nan"
        )
        && !looks_numeric(s);
    if plain { s.to_string() } else { serde_json::to_string(s).unwrap() }
}

fn looks_numeric(s: &str) -> bool {
    let t = s.trim_start_matches(['+', '-']);
    t.starts_with(|c: char| c.is_ascii_digit() || c == '.') && t.chars().all(|c| c.is_ascii_hexdigit() || "._xXoOeE+-:".contains(c))
}

struct YamlFrame {
    map: bool,
    /// Отступ ключей (для объекта) или «-» (для массива).
    indent: usize,
}

struct YamlEmit<'w> {
    w: &'w mut dyn Write,
    stack: Vec<YamlFrame>,
    /// Курсор сразу после «- » (первый ключ объекта пишется в той же строке).
    inline: bool,
    /// Только что записан ключ «key:».
    after_key: bool,
}

impl<'w> YamlEmit<'w> {
    fn new(w: &'w mut dyn Write) -> Self {
        YamlEmit { w, stack: Vec::new(), inline: false, after_key: false }
    }

    fn spaces(&mut self, n: usize) -> io::Result<()> {
        for _ in 0..n {
            self.w.write_all(b" ")?;
        }
        Ok(())
    }

    /// Начало значения: после ключа, элемент массива («- ») или корень.
    /// Возвращает отступ, с которого начинается вложенное содержимое.
    fn begin_value(&mut self) -> io::Result<Option<usize>> {
        if self.after_key {
            self.after_key = false;
            return Ok(None);
        }
        match self.stack.last() {
            Some(f) if !f.map => {
                let ind = f.indent;
                if self.inline {
                    self.inline = false;
                } else {
                    self.spaces(ind)?;
                }
                self.w.write_all(b"- ")?;
                Ok(Some(ind + 2))
            }
            _ => Ok(Some(0)),
        }
    }

    fn start(&mut self, map: bool, len: u64) -> io::Result<()> {
        let key_indent = self.stack.last().map_or(0, |f| f.indent);
        match self.begin_value()? {
            None => {
                // после «key:»
                if len == 0 {
                    return self.w.write_all(if map { b" {}\n" } else { b" []\n" });
                }
                self.w.write_all(b"\n")?;
                let indent = if map { key_indent + 2 } else { key_indent };
                self.stack.push(YamlFrame { map, indent });
            }
            Some(col) => {
                if len == 0 {
                    return self.w.write_all(if map { b"{}\n" } else { b"[]\n" });
                }
                // в элементе массива — содержимое начинается в той же строке
                self.inline = !self.stack.is_empty();
                self.stack.push(YamlFrame { map, indent: col });
            }
        }
        Ok(())
    }
}

impl Emit for YamlEmit<'_> {
    fn start_map(&mut self, len: u64) -> io::Result<()> {
        self.start(true, len)
    }
    fn key(&mut self, k: &str) -> io::Result<()> {
        let ind = self.stack.last().map_or(0, |f| f.indent);
        if self.inline {
            self.inline = false;
        } else {
            self.spaces(ind)?;
        }
        self.w.write_all(yaml_str(k).as_bytes())?;
        self.w.write_all(b":")?;
        self.after_key = true;
        Ok(())
    }
    fn end_map(&mut self) -> io::Result<()> {
        self.stack.pop();
        Ok(())
    }
    fn start_seq(&mut self, len: u64) -> io::Result<()> {
        self.start(false, len)
    }
    fn end_seq(&mut self) -> io::Result<()> {
        self.stack.pop();
        Ok(())
    }
    fn scalar(&mut self, s: Scalar) -> io::Result<()> {
        let after_key = self.after_key;
        self.begin_value()?;
        if after_key {
            self.w.write_all(b" ")?;
        }
        let text = match s {
            Scalar::Str(t) => yaml_str(t),
            Scalar::Num(n) => n.to_string(),
            Scalar::Bool(b) => b.to_string(),
            Scalar::Null => "null".into(),
        };
        self.w.write_all(text.as_bytes())?;
        self.w.write_all(b"\n")
    }
    fn next_document(&mut self) -> io::Result<()> {
        self.w.write_all(b"---\n")
    }
    fn finish(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------- запись XML ----------

/// Имя элемента XML из ключа JSON: недопустимые символы — «_».
pub fn xml_name(k: &str) -> String {
    let mut s: String = k
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':') { c } else { '_' })
        .collect();
    if s.is_empty() || !s.starts_with(|c: char| c.is_alphabetic() || c == '_') || s.to_ascii_lowercase().starts_with("xml") {
        s.insert(0, '_');
    }
    s
}

enum XFrame {
    /// Элемент: открыт ли ещё стартовый тег (можно добавлять атрибуты), были ли дочерние элементы.
    Elem { name: String, tag_open: bool, children: bool, depth: usize },
    /// Массив: имя, которым называются его элементы.
    Seq { name: String, depth: usize },
    /// Объект верхнего уровня с одним ключом: этот ключ — корневой элемент.
    Doc,
}

struct XmlEmit<'w> {
    w: &'w mut dyn Write,
    stack: Vec<XFrame>,
    key: Option<String>,
    /// Всё обёрнуто в <root> (массив или несколько значений верхнего уровня).
    wrapped: bool,
}

fn esc(s: &str, attr: bool) -> String {
    crate::edit::xml_escape(s, if attr { Some(b'"') } else { None })
}

impl<'w> XmlEmit<'w> {
    fn new(w: &'w mut dyn Write) -> Self {
        let _ = w.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        XmlEmit { w, stack: Vec::new(), key: None, wrapped: false }
    }

    fn indent(&mut self, depth: usize) -> io::Result<()> {
        for _ in 0..depth {
            self.w.write_all(b"  ")?;
        }
        Ok(())
    }

    fn wrap(&mut self) -> io::Result<()> {
        if !self.wrapped {
            self.wrapped = true;
            self.w.write_all(b"<root>\n")?;
        }
        Ok(())
    }

    /// Перед дочерним элементом: закрыть «>» стартового тега родителя.
    fn open_parent(&mut self) -> io::Result<()> {
        // ближайший элемент (массивы — это повторы внутри него)
        let parent = self.stack.iter_mut().rev().find(|f| !matches!(f, XFrame::Seq { .. }));
        if let Some(XFrame::Elem { tag_open, children, .. }) = parent {
            if *tag_open {
                *tag_open = false;
                self.w.write_all(b">\n")?;
            } else if !*children {
                // до этого был только текст
                self.w.write_all(b"\n")?;
            }
            *children = true;
        }
        Ok(())
    }

    /// Имя и глубина для нового элемента.
    fn slot(&mut self) -> (String, usize) {
        let k = self.key.take();
        let k = k.as_deref().map(|k| k.trim_start_matches(['@', '#']));
        let base = usize::from(self.wrapped);
        match self.stack.last() {
            Some(XFrame::Seq { name, depth }) => (name.clone(), *depth),
            Some(XFrame::Elem { depth, .. }) => (xml_name(k.unwrap_or("item")), depth + 1),
            Some(XFrame::Doc) => (xml_name(k.unwrap_or("root")), base),
            None => (if self.wrapped { "item".into() } else { "root".into() }, base),
        }
    }
}

impl Emit for XmlEmit<'_> {
    fn start_map(&mut self, len: u64) -> io::Result<()> {
        if self.stack.is_empty() && len == 1 {
            self.stack.push(XFrame::Doc);
            return Ok(());
        }
        self.open_parent()?;
        let (name, depth) = self.slot();
        self.indent(depth)?;
        self.w.write_all(format!("<{name}").as_bytes())?;
        self.stack.push(XFrame::Elem { name, tag_open: true, children: false, depth });
        Ok(())
    }
    fn key(&mut self, k: &str) -> io::Result<()> {
        self.key = Some(k.to_string());
        Ok(())
    }
    fn end_map(&mut self) -> io::Result<()> {
        if let Some(XFrame::Elem { name, tag_open, children, depth }) = self.stack.pop() {
            if tag_open {
                self.w.write_all(b"/>\n")?;
            } else {
                if children {
                    self.indent(depth)?;
                }
                self.w.write_all(format!("</{name}>\n").as_bytes())?;
            }
        }
        Ok(())
    }
    fn start_seq(&mut self, _len: u64) -> io::Result<()> {
        match self.stack.last() {
            Some(XFrame::Elem { .. }) => {
                // массив в ключе — повторяющиеся элементы с этим именем
                let (name, depth) = self.slot();
                self.stack.push(XFrame::Seq { name, depth });
            }
            Some(XFrame::Seq { .. }) => {
                // массив в массиве — <item> со своими <item>
                let (_, depth) = self.slot();
                self.indent(depth)?;
                self.w.write_all(b"<item>\n")?;
                self.stack.push(XFrame::Elem { name: "item".into(), tag_open: false, children: true, depth });
                self.stack.push(XFrame::Seq { name: "item".into(), depth: depth + 1 });
            }
            Some(XFrame::Doc) | None => {
                // на верхнем уровне несколько элементов — общий <root>
                let k = self.key.take();
                self.wrap()?;
                let name = k.as_deref().map(xml_name).unwrap_or_else(|| "item".into());
                self.stack.push(XFrame::Seq { name, depth: 1 });
            }
        }
        Ok(())
    }
    fn end_seq(&mut self) -> io::Result<()> {
        self.stack.pop();
        // закрыть <item>, открытый для массива в массиве
        if let Some(XFrame::Elem { name, .. }) = self.stack.last() {
            if name == "item" && matches!(self.stack.len().checked_sub(2).and_then(|i| self.stack.get(i)), Some(XFrame::Seq { .. })) {
                return self.end_map();
            }
        }
        Ok(())
    }
    fn scalar(&mut self, s: Scalar) -> io::Result<()> {
        let text = match s {
            Scalar::Str(t) => Some(t.to_string()),
            Scalar::Num(n) => Some(n.to_string()),
            Scalar::Bool(b) => Some(b.to_string()),
            Scalar::Null => None,
        };
        // «@атрибут» и «#text» объекта
        if let Some(XFrame::Elem { tag_open, .. }) = self.stack.last() {
            let tag_open = *tag_open;
            match self.key.as_deref() {
                Some(k) if k.starts_with('@') && tag_open => {
                    let name = xml_name(&k[1..]);
                    self.key = None;
                    return self.w.write_all(format!(" {name}=\"{}\"", esc(text.as_deref().unwrap_or(""), true)).as_bytes());
                }
                Some("#text") => {
                    self.key = None;
                    if let Some(XFrame::Elem { tag_open, .. }) = self.stack.last_mut() {
                        if *tag_open {
                            *tag_open = false;
                            self.w.write_all(b">")?;
                        }
                    }
                    return self.w.write_all(esc(text.as_deref().unwrap_or(""), false).as_bytes());
                }
                _ => {}
            }
        }
        self.open_parent()?;
        let (name, depth) = self.slot();
        self.indent(depth)?;
        match text {
            Some(t) => self.w.write_all(format!("<{name}>{}</{name}>\n", esc(&t, false)).as_bytes()),
            None => self.w.write_all(format!("<{name}/>\n").as_bytes()),
        }
    }
    fn next_document(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn multi_root_as_seq(&self) -> bool {
        true
    }
    fn finish(&mut self) -> io::Result<()> {
        if self.wrapped {
            self.w.write_all(b"</root>\n")?;
        }
        Ok(())
    }
}
