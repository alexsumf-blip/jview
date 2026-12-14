//! Проверка XML по схеме XSD (подмножество XML Schema 1.0).
//!
//! Поддерживается то, что встречается в большинстве схем: глобальные и
//! локальные элементы, ref, именованные и вложенные complexType/simpleType,
//! sequence/choice/all с minOccurs/maxOccurs, any, атрибуты (use="required",
//! типы, anyAttribute), group и attributeGroup, complexContent extension/
//! restriction, simpleContent, mixed, встроенные типы (строки, числа, даты,
//! boolean…) и ограничения simpleType (enumeration, pattern, length,
//! min/maxLength, min/maxInclusive/Exclusive, totalDigits, fractionDigits),
//! list и union. Пространства имён сопоставляются по локальному имени.
//!
//! Содержимое проверяется «жадно», как требует правило однозначности
//! частиц (UPA) в XSD, поэтому огромные списки элементов идут потоком.

use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::tr;
use crate::validate::{compile_pattern, Sink, R};
use regex::Regex;
use std::collections::HashMap;

// ---------- маленькое дерево XSD-файла ----------

#[derive(Debug, Default, Clone)]
struct XNode {
    name: String,
    attrs: HashMap<String, String>,
    kids: Vec<XNode>,
}

impl XNode {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.get(k).map(|s| s.as_str())
    }
    fn kids_named<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a XNode> + 'a {
        self.kids.iter().filter(move |k| k.name == n)
    }
    fn kid(&self, n: &str) -> Option<&XNode> {
        self.kids.iter().find(|k| k.name == n)
    }
}

fn local(n: &str) -> &str {
    n.rsplit(':').next().unwrap_or(n)
}

fn build_tree(v: &View, ch: &Child) -> XNode {
    let mut node = XNode { name: local(&crate::xml::name_text(v, ch)).to_string(), ..Default::default() };
    let c = v.container(ch.value.start);
    let mut from = 0;
    while from < c.child_count {
        let list = v.children(&c, from, 1000);
        if list.is_empty() {
            break;
        }
        for k in &list {
            match k.kind {
                ValueKind::Attribute => {
                    let (val, _) = crate::xml::node_text(v, k, usize::MAX);
                    node.attrs.insert(crate::xml::name_text(v, k), val);
                }
                ValueKind::Element => node.kids.push(build_tree(v, k)),
                _ => {}
            }
        }
        from += list.len() as u64;
    }
    node
}

// ---------- модель схемы ----------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Max {
    N(u64),
    Unbounded,
}

impl Max {
    fn allows(self, n: u64) -> bool {
        match self {
            Max::N(m) => n < m,
            Max::Unbounded => true,
        }
    }
}

#[derive(Debug, Clone)]
enum TypeRef {
    /// Имя типа (встроенного или из схемы).
    Named(String),
    Simple(Box<SimpleType>),
    Complex(Box<ComplexType>),
    /// Тип не указан: anyType.
    Any,
}

#[derive(Debug, Clone)]
struct ElemDecl {
    name: String,
    ty: TypeRef,
    fixed: Option<String>,
    nillable: bool,
}

#[derive(Debug, Clone)]
enum Particle {
    Elem(Box<ElemDecl>, u64, Max),
    /// Ссылка на глобальный элемент.
    ElemRef(String, u64, Max),
    Seq(Vec<Particle>, u64, Max),
    Choice(Vec<Particle>, u64, Max),
    All(Vec<Particle>, u64, Max),
    Any(u64, Max),
    GroupRef(String, u64, Max),
}

#[derive(Debug, Clone)]
struct AttrDecl {
    name: String,
    ty: TypeRef,
    required: bool,
    fixed: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ComplexType {
    attrs: Vec<AttrDecl>,
    attr_groups: Vec<String>,
    any_attr: bool,
    content: Option<Particle>,
    mixed: bool,
    /// simpleContent: текст по этому типу.
    simple: Option<TypeRef>,
    /// complexContent extension: базовый тип, чьё содержимое идёт первым.
    extends: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct SimpleType {
    base: Option<String>,
    inline_base: Option<Box<SimpleType>>,
    enumeration: Vec<String>,
    patterns: Vec<Regex>,
    pattern_src: Vec<String>,
    length: Option<usize>,
    min_len: Option<usize>,
    max_len: Option<usize>,
    min_incl: Option<f64>,
    max_incl: Option<f64>,
    min_excl: Option<f64>,
    max_excl: Option<f64>,
    total_digits: Option<usize>,
    fraction_digits: Option<usize>,
    list_of: Option<TypeRef>,
    union_of: Vec<TypeRef>,
}

pub struct Xsd {
    elements: HashMap<String, ElemDecl>,
    types: HashMap<String, TypeDef>,
    groups: HashMap<String, Particle>,
    attr_groups: HashMap<String, (Vec<AttrDecl>, Vec<String>, bool)>,
}

#[derive(Debug, Clone)]
enum TypeDef {
    Simple(SimpleType),
    Complex(ComplexType),
}

fn occurs(n: &XNode) -> (u64, Max) {
    let min = n.attr("minOccurs").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
    let max = match n.attr("maxOccurs").map(|s| s.trim()) {
        Some("unbounded") => Max::Unbounded,
        Some(s) => Max::N(s.parse().unwrap_or(1)),
        None => Max::N(1),
    };
    (min, max)
}

impl Xsd {
    pub fn parse(text: &[u8]) -> Result<Xsd, String> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let p = dir.path().join("schema.xsd");
        std::fs::write(&p, text).map_err(|e| e.to_string())?;
        let doc = crate::Document::open(&p, &crate::OpenOptions::default(), &mut |_, _, _| true).map_err(|e| e.to_string())?;
        let v = doc.view();
        if let Some(e) = &v.idx.error {
            let (off, msg) = (e.offset, &e.message);
            return Err(tr!("помилка в схемі (позиція {off}): {msg}", "ошибка в схеме (позиция {off}): {msg}", "error in the schema (offset {off}): {msg}"));
        }
        let root = v.root();
        let top = v.children(&root, 0, root.child_count as usize);
        let Some(sch) = top.iter().find(|c| c.kind == ValueKind::Element) else {
            return Err(tr!("у схемі немає кореневого елемента", "в схеме нет корневого элемента", "the schema has no root element"));
        };
        let tree = build_tree(&v, sch);
        if tree.name != "schema" {
            return Err(tr!("це не схема XSD (корінь має бути xs:schema)", "это не схема XSD (корень должен быть xs:schema)", "not an XSD schema (the root must be xs:schema)"));
        }
        let mut x = Xsd { elements: HashMap::new(), types: HashMap::new(), groups: HashMap::new(), attr_groups: HashMap::new() };
        for k in &tree.kids {
            let name = k.attr("name").unwrap_or("").to_string();
            match k.name.as_str() {
                "element" => {
                    let d = x.elem_decl(k);
                    x.elements.insert(name, d);
                }
                "complexType" => {
                    let t = x.complex(k);
                    x.types.insert(name, TypeDef::Complex(t));
                }
                "simpleType" => {
                    let t = x.simple(k);
                    x.types.insert(name, TypeDef::Simple(t));
                }
                "group" => {
                    if let Some(p) = k.kids.iter().find_map(|c| x.particle(c)) {
                        x.groups.insert(name, p);
                    }
                }
                "attributeGroup" => {
                    let g = x.attrs_of(k);
                    x.attr_groups.insert(name, g);
                }
                _ => {}
            }
        }
        if x.elements.is_empty() {
            return Err(tr!("у схемі немає глобальних елементів", "в схеме нет глобальных элементов", "the schema declares no global elements"));
        }
        Ok(x)
    }

    fn type_of(&self, n: &XNode) -> TypeRef {
        if let Some(t) = n.attr("type") {
            return TypeRef::Named(local(t).to_string());
        }
        if let Some(c) = n.kid("complexType") {
            return TypeRef::Complex(Box::new(self.complex(c)));
        }
        if let Some(s) = n.kid("simpleType") {
            return TypeRef::Simple(Box::new(self.simple(s)));
        }
        TypeRef::Any
    }

    fn elem_decl(&self, n: &XNode) -> ElemDecl {
        ElemDecl {
            name: n.attr("name").unwrap_or("").to_string(),
            ty: self.type_of(n),
            fixed: n.attr("fixed").map(String::from),
            nillable: n.attr("nillable") == Some("true"),
        }
    }

    fn particle(&self, n: &XNode) -> Option<Particle> {
        let (min, max) = occurs(n);
        let kids = |me: &Self| n.kids.iter().filter_map(|c| me.particle(c)).collect::<Vec<_>>();
        Some(match n.name.as_str() {
            "element" => match n.attr("ref") {
                Some(r) => Particle::ElemRef(local(r).to_string(), min, max),
                None => Particle::Elem(Box::new(self.elem_decl(n)), min, max),
            },
            "sequence" => Particle::Seq(kids(self), min, max),
            "choice" => Particle::Choice(kids(self), min, max),
            "all" => Particle::All(kids(self), min, max),
            "any" => Particle::Any(min, max),
            "group" => Particle::GroupRef(local(n.attr("ref")?).to_string(), min, max),
            _ => return None,
        })
    }

    fn attrs_of(&self, n: &XNode) -> (Vec<AttrDecl>, Vec<String>, bool) {
        let mut attrs = Vec::new();
        let mut groups = Vec::new();
        let mut any = false;
        for k in &n.kids {
            match k.name.as_str() {
                "attribute" => {
                    if k.attr("use") == Some("prohibited") {
                        continue;
                    }
                    let name = k.attr("name").or(k.attr("ref")).map(|s| local(s).to_string()).unwrap_or_default();
                    attrs.push(AttrDecl { name, ty: self.type_of(k), required: k.attr("use") == Some("required"), fixed: k.attr("fixed").map(String::from) });
                }
                "attributeGroup" => {
                    if let Some(r) = k.attr("ref") {
                        groups.push(local(r).to_string());
                    }
                }
                "anyAttribute" => any = true,
                _ => {}
            }
        }
        (attrs, groups, any)
    }

    fn complex(&self, n: &XNode) -> ComplexType {
        let mut t = ComplexType { mixed: n.attr("mixed") == Some("true"), ..Default::default() };
        let mut body = n;
        if let Some(cc) = n.kid("complexContent") {
            if cc.attr("mixed") == Some("true") {
                t.mixed = true;
            }
            if let Some(ext) = cc.kid("extension") {
                t.extends = ext.attr("base").map(|b| local(b).to_string());
                body = ext;
            } else if let Some(res) = cc.kid("restriction") {
                body = res;
            }
        } else if let Some(sc) = n.kid("simpleContent") {
            if let Some(ext) = sc.kid("extension") {
                t.simple = ext.attr("base").map(|b| TypeRef::Named(local(b).to_string()));
                body = ext;
            } else if let Some(res) = sc.kid("restriction") {
                t.simple = Some(TypeRef::Simple(Box::new(self.simple_restriction(res))));
                body = res;
            }
        }
        t.content = body.kids.iter().find_map(|c| match c.name.as_str() {
            "sequence" | "choice" | "all" | "group" => self.particle(c),
            _ => None,
        });
        let (a, g, any) = self.attrs_of(body);
        t.attrs = a;
        t.attr_groups = g;
        t.any_attr = any;
        t
    }

    fn simple_restriction(&self, r: &XNode) -> SimpleType {
        let mut t = SimpleType { base: r.attr("base").map(|b| local(b).to_string()), ..Default::default() };
        if let Some(s) = r.kid("simpleType") {
            t.inline_base = Some(Box::new(self.simple(s)));
        }
        for f in &r.kids {
            let val = f.attr("value").unwrap_or("");
            let num = || val.trim().parse::<f64>().ok();
            let us = || val.trim().parse::<usize>().ok();
            match f.name.as_str() {
                "enumeration" => t.enumeration.push(val.to_string()),
                "pattern" => {
                    if let Some(re) = compile_pattern(&xsd_regex(val), true) {
                        t.patterns.push(re);
                        t.pattern_src.push(val.to_string());
                    }
                }
                "length" => t.length = us(),
                "minLength" => t.min_len = us(),
                "maxLength" => t.max_len = us(),
                "minInclusive" => t.min_incl = num(),
                "maxInclusive" => t.max_incl = num(),
                "minExclusive" => t.min_excl = num(),
                "maxExclusive" => t.max_excl = num(),
                "totalDigits" => t.total_digits = us(),
                "fractionDigits" => t.fraction_digits = us(),
                _ => {}
            }
        }
        t
    }

    fn simple(&self, n: &XNode) -> SimpleType {
        if let Some(r) = n.kid("restriction") {
            return self.simple_restriction(r);
        }
        if let Some(l) = n.kid("list") {
            let item = match l.attr("itemType") {
                Some(t) => TypeRef::Named(local(t).to_string()),
                None => l.kid("simpleType").map(|s| TypeRef::Simple(Box::new(self.simple(s)))).unwrap_or(TypeRef::Any),
            };
            return SimpleType { list_of: Some(item), ..Default::default() };
        }
        if let Some(u) = n.kid("union") {
            let mut members: Vec<TypeRef> = u.attr("memberTypes").unwrap_or("").split_whitespace().map(|t| TypeRef::Named(local(t).to_string())).collect();
            members.extend(u.kids_named("simpleType").map(|s| TypeRef::Simple(Box::new(self.simple(s)))));
            return SimpleType { union_of: members, ..Default::default() };
        }
        SimpleType::default()
    }
}

/// Регулярное выражение XSD -> синтаксис regex (основное совпадает; \i, \c — классы имён).
fn xsd_regex(p: &str) -> String {
    p.replace("\\i", "[A-Za-z_:]").replace("\\c", "[-A-Za-z0-9._:]").replace("\\I", "[^A-Za-z_:]").replace("\\C", "[^-A-Za-z0-9._:]")
}

// ---------- проверка ----------

const CHUNK: usize = 1000;

/// Поток детей элемента: элементы по одному, с запоминанием текста.
struct Cursor<'a> {
    v: View<'a>,
    c: ContainerInfo,
    buf: Vec<Child>,
    buf_from: u64,
    /// Номер следующего ребёнка (среди всех, включая атрибуты и текст).
    pos: u64,
}

impl<'a> Cursor<'a> {
    fn new(v: View<'a>, c: ContainerInfo) -> Self {
        Cursor { v, c, buf: Vec::new(), buf_from: 0, pos: 0 }
    }

    fn get(&mut self, i: u64) -> Option<Child> {
        if i >= self.c.child_count {
            return None;
        }
        if i < self.buf_from || i >= self.buf_from + self.buf.len() as u64 {
            self.buf = self.v.children(&self.c, i, CHUNK);
            self.buf_from = i;
        }
        self.buf.get((i - self.buf_from) as usize).cloned()
    }

    /// Следующий элемент (пропуская атрибуты, текст, комментарии) без сдвига.
    fn peek(&mut self) -> Option<(u64, Child)> {
        let mut i = self.pos;
        loop {
            let ch = self.get(i)?;
            if ch.kind == ValueKind::Element {
                return Some((i, ch));
            }
            i += 1;
        }
    }

    fn take(&mut self) -> Option<Child> {
        let (i, ch) = self.peek()?;
        self.pos = i + 1;
        Some(ch)
    }
}

struct Check<'a, 'x, 'k, 'p> {
    v: View<'a>,
    x: &'x Xsd,
    sink: &'k mut Sink<'p>,
    depth: u32,
}

fn elem_name(v: &View, ch: &Child) -> String {
    local(&crate::xml::name_text(v, ch)).to_string()
}

impl Xsd {
    pub(crate) fn validate(&self, v: &View, sink: &mut Sink) -> R {
        let root = v.root();
        let top = v.children(&root, 0, root.child_count.min(10_000) as usize);
        let Some(el) = top.iter().find(|c| c.kind == ValueKind::Element) else { return Ok(()) };
        let name = elem_name(v, el);
        let path = format!("/{name}");
        let mut ck = Check { v: *v, x: self, sink, depth: 0 };
        match self.elements.get(&name) {
            Some(d) => ck.element(el, d, &path),
            None => {
                let known: Vec<&str> = self.elements.keys().map(|s| s.as_str()).take(8).collect();
                let known = known.join(", ");
                ck.sink.push(
                    el.value.start,
                    &path,
                    tr!(
                        "кореневий елемент «{name}» не оголошено в схемі (є: {known})",
                        "корневой элемент «{name}» не объявлен в схеме (есть: {known})",
                        "root element “{name}” is not declared in the schema (declared: {known})"
                    ),
                )
            }
        }
    }

    fn find_type(&self, n: &str) -> Option<&TypeDef> {
        self.types.get(n)
    }
}

impl<'a, 'x> Check<'a, 'x, '_, '_> {
    fn element(&mut self, ch: &Child, d: &'x ElemDecl, path: &str) -> R {
        self.sink.tick(ch.value.start)?;
        self.depth += 1;
        let r = self.element_inner(ch, d, path);
        self.depth -= 1;
        r
    }

    fn element_inner(&mut self, ch: &Child, d: &'x ElemDecl, path: &str) -> R {
        let c = self.light(ch);
        // xsi:nil="true" — пустой элемент разрешён
        if d.nillable && self.attr_value(&c, "nil").as_deref() == Some("true") {
            return Ok(());
        }
        match &d.ty {
            TypeRef::Any => Ok(()),
            TypeRef::Named(n) => {
                let x = self.x;
                match x.find_type(n) {
                    Some(TypeDef::Complex(ct)) => self.complex(ch, &c, ct, path),
                    Some(TypeDef::Simple(_)) => self.simple_element(ch, &c, &d.ty, d.fixed.as_deref(), path),
                    None if n == "anyType" => Ok(()),
                    None => self.simple_element(ch, &c, &d.ty, d.fixed.as_deref(), path),
                }
            }
            TypeRef::Simple(_) => self.simple_element(ch, &c, &d.ty, d.fixed.as_deref(), path),
            TypeRef::Complex(ct) => self.complex(ch, &c, ct, path),
        }
    }

    /// Контейнер элемента без подсчёта детей (для маленьких это лишний проход).
    fn light(&self, ch: &Child) -> ContainerInfo {
        if self.v.idx.big_at(ch.value.start).is_some() {
            return self.v.container(ch.value.start);
        }
        let end = ch.value.end;
        ContainerInfo { start: ch.value.start, end, kind: crate::CKind::Element, child_count: u64::MAX, truncated: end >= self.v.idx.limit }
    }

    /// Атрибуты элемента (они идут первыми среди детей).
    fn attrs(&self, c: &ContainerInfo) -> Vec<Child> {
        let mut n = 16;
        loop {
            let list = self.v.children(c, 0, n);
            let k = list.iter().take_while(|a| a.kind == ValueKind::Attribute).count();
            if k < list.len() || list.len() < n {
                let mut list = list;
                list.truncate(k);
                return list;
            }
            n *= 4;
        }
    }

    fn attr_value(&self, c: &ContainerInfo, name: &str) -> Option<String> {
        self.attrs(c)
            .iter()
            .find(|a| local(&crate::xml::name_text(&self.v, a)) == name)
            .map(|a| crate::xml::node_text(&self.v, a, usize::MAX).0)
    }

    /// Текст элемента (все текстовые узлы подряд) и есть ли вложенные элементы.
    fn text_of(&self, c: &ContainerInfo) -> (String, Option<Child>) {
        let mut text = String::new();
        let mut from = 0;
        while from < c.child_count {
            let list = self.v.children(c, from, CHUNK);
            let last = list.len() < CHUNK;
            if list.is_empty() {
                break;
            }
            for k in &list {
                match k.kind {
                    ValueKind::Text | ValueKind::CData => {
                        if text.len() < 1 << 20 {
                            text.push_str(&crate::xml::node_text(&self.v, k, 1 << 20).0);
                        }
                    }
                    ValueKind::Element => return (text, Some(k.clone())),
                    _ => {}
                }
            }
            if last {
                break;
            }
            from += list.len() as u64;
        }
        (text, None)
    }

    fn simple_element(&mut self, ch: &Child, c: &ContainerInfo, ty: &TypeRef, fixed: Option<&str>, path: &str) -> R {
        let (text, child) = self.text_of(c);
        if let Some(k) = child {
            let n = elem_name(&self.v, &k);
            return self.sink.push(
                k.value.start,
                &format!("{path}/{n}"),
                tr!("тут дозволено лише текст, а не елемент «{n}»", "здесь разрешён только текст, а не элемент «{n}»", "only text is allowed here, not element “{n}”"),
            );
        }
        // у простого типа атрибутов быть не должно (кроме xmlns/xsi)
        self.check_attrs(c, &[], &[], false, path)?;
        if let Some(f) = fixed {
            if text.trim() != f.trim() {
                return self.sink.push(ch.value.start, path, tr!("значення має бути «{f}»", "значение должно быть «{f}»", "value must be “{f}”"));
            }
        }
        if let Some(msg) = self.simple_value(ty, &text) {
            self.sink.push(ch.value.start, path, msg)?;
        }
        Ok(())
    }

    fn collect_attrs(&self, ct: &ComplexType, attrs: &mut Vec<AttrDecl>, any: &mut bool) {
        attrs.extend(ct.attrs.iter().cloned());
        *any |= ct.any_attr;
        let mut groups = ct.attr_groups.clone();
        let mut seen = 0;
        while let Some(g) = groups.pop() {
            seen += 1;
            if seen > 100 {
                break;
            }
            if let Some((a, gg, an)) = self.x.attr_groups.get(&g) {
                attrs.extend(a.iter().cloned());
                groups.extend(gg.iter().cloned());
                *any |= *an;
            }
        }
        if let Some(base) = &ct.extends {
            if let Some(TypeDef::Complex(b)) = self.x.find_type(base) {
                if self.depth < 64 {
                    self.collect_attrs(b, attrs, any);
                }
            }
        }
    }

    fn check_attrs(&mut self, c: &ContainerInfo, decls: &[AttrDecl], _groups: &[String], any: bool, path: &str) -> R {
        let attrs = self.attrs(c);
        let mut present: Vec<String> = Vec::new();
        for a in &attrs {
            let full = crate::xml::name_text(&self.v, a);
            if full == "xmlns" || full.starts_with("xmlns:") || full.starts_with("xsi:") || full.starts_with("xml:") {
                continue;
            }
            let n = local(&full).to_string();
            let ap = format!("{path}/@{n}");
            match decls.iter().find(|d| d.name == n) {
                Some(d) => {
                    let (val, _) = crate::xml::node_text(&self.v, a, usize::MAX);
                    if let Some(f) = &d.fixed {
                        if val.trim() != f.trim() {
                            self.sink.push(a.value.start, &ap, tr!("значення має бути «{f}»", "значение должно быть «{f}»", "value must be “{f}”"))?;
                        }
                    }
                    if let Some(msg) = self.simple_value(&d.ty, &val) {
                        self.sink.push(a.value.start, &ap, msg)?;
                    }
                }
                None if !any => {
                    self.sink.push(a.value.start, &ap, tr!("атрибут «{n}» не оголошено в схемі", "атрибут «{n}» не объявлен в схеме", "attribute “{n}” is not declared in the schema"))?;
                }
                None => {}
            }
            present.push(n);
        }
        for d in decls.iter().filter(|d| d.required) {
            if !present.contains(&d.name) {
                let n = &d.name;
                self.sink.push(c.start, path, tr!("немає обов'язкового атрибута «{n}»", "нет обязательного атрибута «{n}»", "missing required attribute “{n}”"))?;
            }
        }
        Ok(())
    }

    fn complex(&mut self, ch: &Child, c: &ContainerInfo, ct: &'x ComplexType, path: &str) -> R {
        let mut attrs = Vec::new();
        let mut any = false;
        self.collect_attrs(ct, &mut attrs, &mut any);
        self.check_attrs(c, &attrs, &[], any, path)?;
        if let Some(st) = &ct.simple {
            let (text, child) = self.text_of(c);
            if let Some(k) = child {
                let n = elem_name(&self.v, &k);
                return self.sink.push(k.value.start, &format!("{path}/{n}"), tr!("тут дозволено лише текст, а не елемент «{n}»", "здесь разрешён только текст, а не элемент «{n}»", "only text is allowed here, not element “{n}”"));
            }
            if let Some(msg) = self.simple_value(st, &text) {
                self.sink.push(ch.value.start, path, msg)?;
            }
            return Ok(());
        }
        // содержимое: база (extension) + своё, по порядку
        let x = self.x;
        let mut parts: Vec<&'x Particle> = Vec::new();
        let mut mixed = ct.mixed;
        let mut base = ct.extends.as_deref();
        let mut guard = 0;
        while let Some(b) = base {
            guard += 1;
            if guard > 32 {
                break;
            }
            match x.find_type(b) {
                Some(TypeDef::Complex(bt)) => {
                    if let Some(p) = &bt.content {
                        parts.push(p);
                    }
                    mixed |= bt.mixed;
                    base = bt.extends.as_deref();
                }
                _ => break,
            }
        }
        parts.reverse();
        if let Some(p) = &ct.content {
            parts.push(p);
        }
        let mut cur = Cursor::new(self.v, *c);
        // текст в элементе без mixed — ошибка
        if !mixed {
            let text = Self::direct_text(&self.v, &mut cur);
            if !text.trim().is_empty() {
                let t: String = text.trim().chars().take(40).collect();
                self.sink.push(ch.value.start, path, tr!("тут не дозволено текст («{t}»)", "здесь не разрешён текст («{t}»)", "text is not allowed here (“{t}”)"))?;
            }
        }
        let mut seen: HashMap<String, u64> = HashMap::new();
        for p in parts {
            self.run(p, &mut cur, path, &mut seen, c, true)?;
        }
        if let Some((_, k)) = cur.peek() {
            let n = elem_name(&self.v, &k);
            let cnt = seen.entry(n.clone()).or_insert(0);
            *cnt += 1;
            let p = format!("{path}/{n}[{cnt}]");
            self.sink.push(k.value.start, &p, tr!("неочікуваний елемент «{n}»", "неожиданный элемент «{n}»", "unexpected element “{n}”"))?;
        }
        Ok(())
    }

    /// Текст прямо внутри элемента (между дочерними), в первых ~1000 узлах.
    fn direct_text(v: &View, cur: &mut Cursor) -> String {
        let mut t = String::new();
        cur.get(0);
        for k in &cur.buf {
            if matches!(k.kind, ValueKind::Text | ValueKind::CData) {
                t.push_str(&crate::xml::node_text(v, k, 200).0);
                if !t.trim().is_empty() {
                    break;
                }
            }
        }
        t
    }

    /// Может ли частица начаться с элемента `name` (для choice и необязательных частей).
    fn starts_with(&self, p: &Particle, name: &str, depth: u32) -> bool {
        if depth > 32 {
            return false;
        }
        match p {
            Particle::Elem(d, ..) => d.name == name,
            Particle::ElemRef(r, ..) => r == name,
            Particle::Any(..) => true,
            Particle::Seq(items, ..) => {
                for it in items {
                    if self.starts_with(it, name, depth + 1) {
                        return true;
                    }
                    if self.min_of(it) > 0 {
                        return false;
                    }
                }
                false
            }
            Particle::Choice(items, ..) | Particle::All(items, ..) => items.iter().any(|it| self.starts_with(it, name, depth + 1)),
            Particle::GroupRef(g, ..) => self.x.groups.get(g).is_some_and(|p| self.starts_with(p, name, depth + 1)),
        }
    }

    /// Может ли одно повторение частицы быть пустым (без учёта её собственного minOccurs).
    fn inner_nullable(&self, p: &Particle, depth: u32) -> bool {
        if depth > 32 {
            return true;
        }
        let n = |q: &Particle| self.min_of(q) == 0 || self.inner_nullable(q, depth + 1);
        match p {
            Particle::Elem(..) | Particle::ElemRef(..) | Particle::Any(..) => false,
            Particle::Seq(items, ..) | Particle::All(items, ..) => items.iter().all(n),
            Particle::Choice(items, ..) => items.is_empty() || items.iter().any(n),
            Particle::GroupRef(g, ..) => self.x.groups.get(g).is_none_or(n),
        }
    }

    fn min_of(&self, p: &Particle) -> u64 {
        match p {
            Particle::Elem(_, m, _) | Particle::ElemRef(_, m, _) | Particle::Any(m, _) | Particle::GroupRef(_, m, _) => *m,
            Particle::Seq(_, m, _) | Particle::Choice(_, m, _) | Particle::All(_, m, _) => *m,
        }
    }

    /// Описание того, что ожидалось (для сообщения).
    fn expect_name(&self, p: &Particle) -> String {
        match p {
            Particle::Elem(d, ..) => d.name.clone(),
            Particle::ElemRef(r, ..) => r.clone(),
            Particle::Any(..) => "*".into(),
            Particle::Seq(items, ..) => items.iter().find(|i| self.min_of(i) > 0).or(items.first()).map(|i| self.expect_name(i)).unwrap_or_default(),
            Particle::Choice(items, ..) | Particle::All(items, ..) => items.iter().map(|i| self.expect_name(i)).take(5).collect::<Vec<_>>().join(" | "),
            Particle::GroupRef(g, ..) => self.x.groups.get(g).map(|p| self.expect_name(p)).unwrap_or_else(|| g.clone()),
        }
    }

    fn child_path(&self, path: &str, n: &str, seen: &mut HashMap<String, u64>) -> String {
        let cnt = seen.entry(n.to_string()).or_insert(0);
        *cnt += 1;
        format!("{path}/{n}[{cnt}]")
    }

    /// Пройти частицу `p` (с её minOccurs/maxOccurs) по курсору. `report` — сообщать о нехватке.
    /// Возвращает число повторений, которые удалось сопоставить.
    fn run(&mut self, p: &'x Particle, cur: &mut Cursor, path: &str, seen: &mut HashMap<String, u64>, parent: &ContainerInfo, report: bool) -> R<u64> {
        let (min, max) = match p {
            Particle::Elem(_, a, b) | Particle::ElemRef(_, a, b) | Particle::Any(a, b) | Particle::GroupRef(_, a, b) => (*a, *b),
            Particle::Seq(_, a, b) | Particle::Choice(_, a, b) | Particle::All(_, a, b) => (*a, *b),
        };
        let is_leaf = matches!(p, Particle::Elem(..) | Particle::ElemRef(..) | Particle::Any(..));
        let mut n = 0u64;
        while max.allows(n) {
            let next = cur.peek().map(|(_, k)| elem_name(&self.v, &k));
            let start_ok = match &next {
                Some(name) => self.starts_with(p, name, 0),
                None => false,
            };
            if !start_ok {
                if n >= min || is_leaf {
                    break;
                }
                // обязательная группа не начинается с этого элемента: если она может быть
                // пустой — засчитываем, иначе заходим внутрь, чтобы сообщить, чего не хватает
                if !self.inner_nullable(p, 0) && report {
                    self.once(p, cur, path, seen, parent)?;
                }
                n += 1;
                continue;
            }
            let before = cur.pos;
            self.once(p, cur, path, seen, parent)?;
            n += 1;
            if cur.pos == before {
                break; // ничего не съели — не зацикливаемся
            }
        }
        if n < min && report && is_leaf {
            let want = self.expect_name(p);
            let found = cur.peek().map(|(_, k)| elem_name(&self.v, &k));
            let (off, p2) = match cur.peek() {
                Some((_, k)) => {
                    let nm = elem_name(&self.v, &k);
                    let cnt = seen.get(&nm).copied().unwrap_or(0) + 1;
                    (k.value.start, format!("{path}/{nm}[{cnt}]"))
                }
                None => (parent.start, path.to_string()),
            };
            let msg = match found {
                Some(f) => tr!("очікувався елемент «{want}», а тут «{f}»", "ожидался элемент «{want}», а здесь «{f}»", "expected element “{want}”, found “{f}”"),
                None => tr!("бракує елемента «{want}»", "не хватает элемента «{want}»", "missing element “{want}”"),
            };
            self.sink.push(off, &p2, msg)?;
        }
        Ok(n)
    }

    /// Одно повторение частицы.
    fn once(&mut self, p: &'x Particle, cur: &mut Cursor, path: &str, seen: &mut HashMap<String, u64>, parent: &ContainerInfo) -> R {
        match p {
            Particle::Elem(..) | Particle::ElemRef(..) | Particle::Any(..) => {
                let Some(k) = cur.take() else { return Ok(()) };
                let name = elem_name(&self.v, &k);
                let cp = self.child_path(path, &name, seen);
                let x = self.x;
                match p {
                    Particle::Elem(d, ..) => self.element(&k, d, &cp),
                    // ссылка на необъявленный элемент: содержимое не проверяем
                    Particle::ElemRef(r, ..) => match x.elements.get(r) {
                        Some(d) => self.element(&k, d, &cp),
                        None => Ok(()),
                    },
                    // xs:any (processContents=lax): проверим, если элемент объявлен глобально
                    _ => match x.elements.get(&name) {
                        Some(d) => self.element(&k, d, &cp),
                        None => Ok(()),
                    },
                }
            }
            Particle::Seq(items, ..) => {
                for it in items {
                    self.run(it, cur, path, seen, parent, true)?;
                }
                Ok(())
            }
            Particle::Choice(items, ..) => {
                let name = cur.peek().map(|(_, k)| elem_name(&self.v, &k)).unwrap_or_default();
                match items.iter().find(|it| self.starts_with(it, &name, 0)) {
                    Some(it) => {
                        self.run(it, cur, path, seen, parent, true)?;
                    }
                    None => {
                        let want = self.expect_name(p);
                        let (off, p2, msg) = match cur.peek() {
                            Some((_, k)) => {
                                let f = elem_name(&self.v, &k);
                                let cnt = seen.get(&f).copied().unwrap_or(0) + 1;
                                (k.value.start, format!("{path}/{f}[{cnt}]"), tr!("очікувався елемент «{want}», а тут «{f}»", "ожидался элемент «{want}», а здесь «{f}»", "expected element “{want}”, found “{f}”"))
                            }
                            None => (parent.start, path.to_string(), tr!("бракує елемента «{want}»", "не хватает элемента «{want}»", "missing element “{want}”")),
                        };
                        self.sink.push(off, &p2, msg)?;
                    }
                }
                Ok(())
            }
            Particle::All(items, ..) => {
                let mut done = vec![false; items.len()];
                while let Some((_, k)) = cur.peek() {
                    let name = elem_name(&self.v, &k);
                    let Some(i) = items.iter().enumerate().position(|(i, it)| !done[i] && self.starts_with(it, &name, 0)) else { break };
                    done[i] = true;
                    self.once(&items[i], cur, path, seen, parent)?;
                }
                for (i, it) in items.iter().enumerate() {
                    if !done[i] && self.min_of(it) > 0 {
                        let want = self.expect_name(it);
                        self.sink.push(parent.start, path, tr!("бракує елемента «{want}»", "не хватает элемента «{want}»", "missing element “{want}”"))?;
                    }
                }
                Ok(())
            }
            Particle::GroupRef(g, ..) => match self.x.groups.get(g) {
                Some(gp) => {
                    // у группы свои min/max внутри; здесь — одно повторение ссылки
                    self.run(gp, cur, path, seen, parent, true).map(|_| ())
                }
                None => Ok(()),
            },
        }
    }

    /// Проверить текст по простому типу; Some(сообщение) — не подходит.
    fn simple_value(&self, ty: &TypeRef, text: &str) -> Option<String> {
        self.simple_value_d(ty, text, 0)
    }

    fn simple_value_d(&self, ty: &TypeRef, text: &str, depth: u32) -> Option<String> {
        if depth > 32 {
            return None;
        }
        match ty {
            TypeRef::Any | TypeRef::Complex(_) => None,
            TypeRef::Named(n) => match self.x.find_type(n) {
                Some(TypeDef::Simple(st)) => self.simple_type(st, text, depth + 1),
                Some(TypeDef::Complex(_)) => None,
                None => builtin(n, text),
            },
            TypeRef::Simple(st) => self.simple_type(st, text, depth + 1),
        }
    }

    fn simple_type(&self, st: &SimpleType, text: &str, depth: u32) -> Option<String> {
        if let Some(item) = &st.list_of {
            for w in text.split_whitespace() {
                if let Some(m) = self.simple_value_d(item, w, depth) {
                    return Some(m);
                }
            }
            return None;
        }
        if !st.union_of.is_empty() {
            if st.union_of.iter().any(|t| self.simple_value_d(t, text, depth).is_none()) {
                return None;
            }
            let t = short(text);
            return Some(tr!("«{t}» не підходить під жоден тип об'єднання", "«{t}» не подходит ни под один тип объединения", "“{t}” matches none of the union member types"));
        }
        // сначала база
        if let Some(b) = &st.inline_base {
            if let Some(m) = self.simple_type(b, text, depth + 1) {
                return Some(m);
            }
        } else if let Some(b) = &st.base {
            if let Some(m) = self.simple_value_d(&TypeRef::Named(b.clone()), text, depth + 1) {
                return Some(m);
            }
        }
        // строковые типы сохраняют пробелы, остальные — нет
        let keep_ws = st.base.as_deref().is_some_and(|b| b == "string" || b == "normalizedString");
        let val = if keep_ws { text.to_string() } else { text.split_whitespace().collect::<Vec<_>>().join(" ") };
        let t = short(&val);
        if !st.enumeration.is_empty() && !st.enumeration.iter().any(|e| *e == val) {
            let list = st.enumeration.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
            return Some(tr!("«{t}» не з переліку: {list}", "«{t}» не из списка: {list}", "“{t}” is not one of: {list}"));
        }
        for (re, src) in st.patterns.iter().zip(&st.pattern_src) {
            if !re.is_match(&val) {
                return Some(tr!("«{t}» не відповідає шаблону {src}", "«{t}» не подходит под шаблон {src}", "“{t}” does not match the pattern {src}"));
            }
        }
        let len = val.chars().count();
        if let Some(l) = st.length {
            if len != l {
                return Some(tr!("довжина {len}, а має бути {l}", "длина {len}, а должна быть {l}", "length is {len}, must be {l}"));
            }
        }
        if let Some(l) = st.min_len {
            if len < l {
                return Some(tr!("довжина {len} менша за {l}", "длина {len} меньше {l}", "length {len} is less than {l}"));
            }
        }
        if let Some(l) = st.max_len {
            if len > l {
                return Some(tr!("довжина {len} більша за {l}", "длина {len} больше {l}", "length {len} is greater than {l}"));
            }
        }
        let num = || val.trim().parse::<f64>().ok();
        if let (Some(m), Some(x)) = (st.min_incl, num()) {
            if x < m {
                return Some(tr!("{x} менше за мінімум {m}", "{x} меньше минимума {m}", "{x} is less than the minimum {m}"));
            }
        }
        if let (Some(m), Some(x)) = (st.max_incl, num()) {
            if x > m {
                return Some(tr!("{x} більше за максимум {m}", "{x} больше максимума {m}", "{x} is greater than the maximum {m}"));
            }
        }
        if let (Some(m), Some(x)) = (st.min_excl, num()) {
            if x <= m {
                return Some(tr!("{x} має бути більше {m}", "{x} должно быть больше {m}", "{x} must be greater than {m}"));
            }
        }
        if let (Some(m), Some(x)) = (st.max_excl, num()) {
            if x >= m {
                return Some(tr!("{x} має бути менше {m}", "{x} должно быть меньше {m}", "{x} must be less than {m}"));
            }
        }
        let digits = val.trim().trim_start_matches(['+', '-']);
        if let Some(td) = st.total_digits {
            let n = digits.chars().filter(|c| c.is_ascii_digit()).count();
            if n > td {
                return Some(tr!("цифр {n}, а можна не більше {td}", "цифр {n}, а можно не больше {td}", "{n} digits, at most {td} allowed"));
            }
        }
        if let Some(fd) = st.fraction_digits {
            let n = digits.split_once('.').map_or(0, |(_, f)| f.len());
            if n > fd {
                return Some(tr!("знаків після коми {n}, а можна не більше {fd}", "знаков после запятой {n}, а можно не больше {fd}", "{n} fraction digits, at most {fd} allowed"));
            }
        }
        None
    }
}

fn short(s: &str) -> String {
    if s.chars().count() > 60 { s.chars().take(60).collect::<String>() + "…" } else { s.to_string() }
}

/// Встроенные типы XSD.
fn builtin(name: &str, text: &str) -> Option<String> {
    let v = text.trim();
    let t = short(v);
    let int_range = |lo: i128, hi: i128| -> Option<String> {
        match v.strip_prefix('+').unwrap_or(v).parse::<i128>() {
            Ok(x) if x >= lo && x <= hi => None,
            Ok(_) => Some(tr!("«{t}» поза межами типу {name}", "«{t}» вне диапазона типа {name}", "“{t}” is out of range for {name}")),
            Err(_) => Some(tr!("«{t}» — не ціле число ({name})", "«{t}» — не целое число ({name})", "“{t}” is not an integer ({name})")),
        }
    };
    let bad = || Some(tr!("«{t}» не є значенням типу {name}", "«{t}» не является значением типа {name}", "“{t}” is not a valid {name}"));
    match name {
        "string" | "normalizedString" | "token" | "anyURI" | "QName" | "NOTATION" | "Name" | "NCName" | "ID" | "IDREF" | "IDREFS" | "ENTITY" | "ENTITIES"
        | "NMTOKEN" | "NMTOKENS" | "language" | "anySimpleType" | "anyType" | "base64Binary" | "hexBinary" => {
            if name == "hexBinary" && (v.len() % 2 != 0 || !v.chars().all(|c| c.is_ascii_hexdigit())) {
                return bad();
            }
            None
        }
        "boolean" => {
            if matches!(v, "true" | "false" | "1" | "0") {
                None
            } else {
                bad()
            }
        }
        "decimal" => {
            static D: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"^[+-]?(\d+(\.\d*)?|\.\d+)$").unwrap());
            if D.is_match(v) { None } else { bad() }
        }
        "float" | "double" => {
            if matches!(v, "INF" | "-INF" | "+INF" | "NaN") || (v.parse::<f64>().is_ok() && !v.contains(['i', 'n', 'I', 'N'])) {
                None
            } else {
                bad()
            }
        }
        "integer" => int_range(i128::MIN, i128::MAX),
        "long" => int_range(i64::MIN as i128, i64::MAX as i128),
        "int" => int_range(i32::MIN as i128, i32::MAX as i128),
        "short" => int_range(i16::MIN as i128, i16::MAX as i128),
        "byte" => int_range(i8::MIN as i128, i8::MAX as i128),
        "nonNegativeInteger" => int_range(0, i128::MAX),
        "positiveInteger" => int_range(1, i128::MAX),
        "nonPositiveInteger" => int_range(i128::MIN, 0),
        "negativeInteger" => int_range(i128::MIN, -1),
        "unsignedLong" => int_range(0, u64::MAX as i128),
        "unsignedInt" => int_range(0, u32::MAX as i128),
        "unsignedShort" => int_range(0, u16::MAX as i128),
        "unsignedByte" => int_range(0, u8::MAX as i128),
        "date" | "dateTime" | "time" => {
            let tz = r"(Z|[+-]\d{2}:\d{2})?";
            let re = match name {
                "date" => format!(r"^-?\d{{4,}}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01]){tz}$"),
                "time" => format!(r"^([01]\d|2[0-4]):[0-5]\d:[0-5]\d(\.\d+)?{tz}$"),
                _ => format!(r"^-?\d{{4,}}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])T([01]\d|2[0-4]):[0-5]\d:[0-5]\d(\.\d+)?{tz}$"),
            };
            if Regex::new(&re).unwrap().is_match(v) { None } else { bad() }
        }
        "gYear" => {
            if Regex::new(r"^-?\d{4,}(Z|[+-]\d{2}:\d{2})?$").unwrap().is_match(v) { None } else { bad() }
        }
        "duration" => {
            let ok = Regex::new(r"^-?P(\d+Y)?(\d+M)?(\d+D)?(T(\d+H)?(\d+M)?(\d+(\.\d+)?S)?)?$").unwrap().is_match(v);
            if ok && !v.ends_with('P') && !v.ends_with('T') {
                None
            } else {
                bad()
            }
        }
        _ => None,
    }
}
