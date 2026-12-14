//! Проверка документа по схеме: JSON Schema (для JSON/NDJSON) и XSD (для XML).
//!
//! Документ не загружается в память целиком: валидатор идёт по ленивому
//! дереву (`View`), как поиск и сравнение. Схема маленькая и читается целиком.
//!
//! JSON Schema: поддерживаются draft-04…2020-12 в объёме, нужном на практике:
//! type, enum, const, числа (minimum/maximum/exclusive*/multipleOf), строки
//! (minLength/maxLength/pattern/format), массивы (items/prefixItems/
//! additionalItems/min/maxItems/uniqueItems/contains), объекты (properties/
//! patternProperties/additionalProperties/required/min/maxProperties/
//! propertyNames/dependentRequired/dependencies), allOf/anyOf/oneOf/not,
//! if/then/else, $ref внутри схемы (#, #/$defs/…, #/definitions/…).
//! В NDJSON схема применяется к каждой строке.

use crate::node::{Child, ValueKind, View};
use crate::{tr, ContainerInfo};
use regex::Regex;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// Одна найденная проблема.
#[derive(Clone, Debug)]
pub struct Problem {
    /// Где в документе (для перехода к узлу).
    pub offset: u64,
    /// Путь: `$.users[3].age` или `/catalog/book[2]/@id`.
    pub path: String,
    pub message: String,
}

pub struct Report {
    pub problems: Vec<Problem>,
    /// Проблем больше, чем предел: показаны первые.
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Cancelled;

/// Загруженная схема.
pub enum Schema {
    Json(JsonSchema),
    Xsd(crate::xsd::Xsd),
}

impl Schema {
    /// Прочитать схему из файла: XML — это XSD, иначе JSON Schema.
    pub fn load(path: &std::path::Path) -> Result<Schema, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Schema, String> {
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        if crate::looks_like_xml(text) {
            return crate::xsd::Xsd::parse(text).map(Schema::Xsd);
        }
        let root: Value = serde_json::from_slice(text).map_err(|e| {
            let e = e.to_string();
            tr!("схема не є коректним JSON: {e}", "схема не является корректным JSON: {e}", "the schema is not valid JSON: {e}")
        })?;
        if !root.is_object() && !root.is_boolean() {
            return Err(tr!("схема має бути об'єктом JSON", "схема должна быть объектом JSON", "the schema must be a JSON object"));
        }
        Ok(Schema::Json(JsonSchema { root }))
    }

    pub fn is_xsd(&self) -> bool {
        matches!(self, Schema::Xsd(_))
    }
}

/// Проверить документ. `max` — предел числа проблем, `progress(сделано, всего)` -> false = отмена.
pub fn validate(v: &View, schema: &Schema, max: usize, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Report, Cancelled> {
    let mut sink = Sink { out: Vec::new(), max, full: false, steps: 0, total: v.data.len() as u64, progress };
    let r = match schema {
        Schema::Json(s) => {
            if v.idx.xml {
                sink.out.push(Problem {
                    offset: 0,
                    path: "/".into(),
                    message: tr!(
                        "JSON Schema перевіряє лише JSON; для XML потрібна схема XSD",
                        "JSON Schema проверяет только JSON; для XML нужна схема XSD",
                        "JSON Schema checks JSON only; XML needs an XSD schema"
                    ),
                });
                Ok(())
            } else {
                JsonCheck { v: *v, s, sink: &mut sink, quiet: 0, regex: RefCell::new(HashMap::new()) }.document()
            }
        }
        Schema::Xsd(x) => {
            if !v.idx.xml {
                sink.out.push(Problem {
                    offset: 0,
                    path: "$".into(),
                    message: tr!(
                        "Схема XSD перевіряє лише XML; для JSON потрібна JSON Schema",
                        "Схема XSD проверяет только XML; для JSON нужна JSON Schema",
                        "An XSD schema checks XML only; JSON needs a JSON Schema"
                    ),
                });
                Ok(())
            } else {
                x.validate(v, &mut sink)
            }
        }
    };
    match r {
        Err(Stop::Cancel) => Err(Cancelled),
        _ => {
            let total = sink.total;
            (sink.progress)(total, total);
            Ok(Report { problems: sink.out, truncated: sink.full })
        }
    }
}

/// Итог для строки состояния.
pub fn summary(r: &Report) -> String {
    let n = r.problems.len();
    if n == 0 {
        return tr!("Документ відповідає схемі", "Документ соответствует схеме", "The document matches the schema");
    }
    let more = if r.truncated { "+" } else { "" };
    tr!("Невідповідностей схемі: {n}{more}", "Несоответствий схеме: {n}{more}", "Schema problems: {n}{more}")
}

// ---------- общее ----------

pub(crate) enum Stop {
    Full,
    Cancel,
}

pub(crate) type R<T = ()> = Result<T, Stop>;

pub(crate) struct Sink<'p> {
    pub out: Vec<Problem>,
    max: usize,
    full: bool,
    steps: u64,
    total: u64,
    progress: &'p mut dyn FnMut(u64, u64) -> bool,
}

impl Sink<'_> {
    pub fn tick(&mut self, pos: u64) -> R {
        self.steps += 1;
        if self.steps % 1024 == 0 && !(self.progress)(pos, self.total) {
            return Err(Stop::Cancel);
        }
        Ok(())
    }

    pub fn push(&mut self, offset: u64, path: &str, message: String) -> R {
        if self.out.len() >= self.max {
            self.full = true;
            return Err(Stop::Full);
        }
        self.out.push(Problem { offset, path: path.to_string(), message });
        Ok(())
    }
}

pub(crate) fn json_key_segment(k: &str) -> String {
    let ident = !k.is_empty()
        && k.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        && !k.chars().next().unwrap().is_ascii_digit();
    if ident {
        format!(".{k}")
    } else {
        format!("[\"{}\"]", k.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Шаблон регулярного выражения в стиле схем (ECMA / XSD) -> regex.
pub(crate) fn compile_pattern(p: &str, anchored: bool) -> Option<Regex> {
    let src = if anchored { format!("^(?:{p})$") } else { p.to_string() };
    Regex::new(&src).ok()
}

/// Проверка распространённых форматов (format в JSON Schema, встроенные типы XSD).
pub(crate) fn check_format(fmt: &str, s: &str) -> Option<bool> {
    static RX: std::sync::LazyLock<HashMap<&'static str, Regex>> = std::sync::LazyLock::new(|| {
        let mut m = HashMap::new();
        let tz = r"(Z|[+-]\d{2}:\d{2})";
        m.insert("date", Regex::new(r"^\d{4}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])$").unwrap());
        m.insert("time", Regex::new(&format!(r"^([01]\d|2[0-3]):[0-5]\d:([0-5]\d|60)(\.\d+)?{tz}?$")).unwrap());
        m.insert(
            "date-time",
            Regex::new(&format!(r"^\d{{4}}-(0[1-9]|1[0-2])-(0[1-9]|[12]\d|3[01])[Tt ]([01]\d|2[0-3]):[0-5]\d:([0-5]\d|60)(\.\d+)?{tz}$")).unwrap(),
        );
        m.insert("email", Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").unwrap());
        m.insert("uuid", Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$").unwrap());
        m.insert("ipv4", Regex::new(r"^((25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)$").unwrap());
        m.insert("uri", Regex::new(r"^[A-Za-z][A-Za-z0-9+.\-]*:[^\s]*$").unwrap());
        m.insert("hostname", Regex::new(r"^(?i)[a-z0-9]([a-z0-9\-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9\-]{0,61}[a-z0-9])?)*$").unwrap());
        m
    });
    match fmt {
        "ipv6" => Some(s.parse::<std::net::Ipv6Addr>().is_ok()),
        _ => RX.get(fmt).map(|r| r.is_match(s)),
    }
}

fn json_type_name(k: ValueKind) -> &'static str {
    match k {
        ValueKind::Object => "object",
        ValueKind::Array => "array",
        ValueKind::String => "string",
        ValueKind::Number => "number",
        ValueKind::Bool => "boolean",
        ValueKind::Null => "null",
        _ => "invalid",
    }
}

// ---------- JSON Schema ----------

pub struct JsonSchema {
    root: Value,
}

impl JsonSchema {
    /// `$ref` внутри этой схемы: "#", "#/$defs/x", "#/definitions/x" (JSON Pointer).
    fn resolve(&self, r: &str) -> Option<&Value> {
        let ptr = r.strip_prefix('#')?;
        if ptr.is_empty() {
            return Some(&self.root);
        }
        let mut cur = &self.root;
        for raw in ptr.strip_prefix('/')?.split('/') {
            let seg = percent_decode(raw).replace("~1", "/").replace("~0", "~");
            cur = match cur {
                Value::Object(m) => m.get(&seg)?,
                Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(cur)
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(x) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Путь до узла, собирается только когда нужно сообщить о проблеме.
enum Seg<'a> {
    Root,
    Key(&'a str),
    Index(u64),
}

struct JPath<'a> {
    up: Option<&'a JPath<'a>>,
    seg: Seg<'a>,
}

impl JPath<'_> {
    const ROOT: JPath<'static> = JPath { up: None, seg: Seg::Root };

    fn render(&self) -> String {
        let mut parts = Vec::new();
        let mut cur = Some(self);
        while let Some(p) = cur {
            parts.push(p);
            cur = p.up;
        }
        let mut out = String::new();
        for p in parts.into_iter().rev() {
            match &p.seg {
                Seg::Root => out.push('$'),
                Seg::Key(k) => out.push_str(&json_key_segment(k)),
                Seg::Index(i) => out.push_str(&format!("[{i}]")),
            }
        }
        out
    }
}

struct JsonCheck<'a, 's, 'k, 'p> {
    v: View<'a>,
    s: &'s JsonSchema,
    sink: &'k mut Sink<'p>,
    /// > 0: внутри anyOf/oneOf/not/if — только узнаём «подходит ли», без записи проблем.
    quiet: u32,
    regex: RefCell<HashMap<String, Option<Regex>>>,
}

const CHUNK: usize = 1000;

impl<'a> JsonCheck<'a, '_, '_, '_> {
    fn document(&mut self) -> R {
        let root = self.v.root();
        let schema = &self.s.root;
        if root.child_count == 1 {
            let ch = self.v.children(&root, 0, 1).remove(0);
            self.check(schema, &ch, &JPath::ROOT).map(|_| ())
        } else {
            // NDJSON: схема — для каждой строки
            let mut from = 0;
            while from < root.child_count {
                let list = self.v.children(&root, from, CHUNK);
                if list.is_empty() {
                    break;
                }
                for ch in &list {
                    let p = JPath { up: Some(&JPath::ROOT), seg: Seg::Index(ch.index) };
                    self.check(schema, ch, &p)?;
                }
                from += list.len() as u64;
            }
            Ok(())
        }
    }

    fn offset(ch: &Child) -> u64 {
        ch.key.map_or(ch.value.start, |k| k.start)
    }

    /// Сообщить о проблеме; возвращает false (узел не подходит).
    fn fail(&mut self, ch: &Child, path: &JPath, msg: String) -> R<bool> {
        if self.quiet == 0 {
            self.sink.push(Self::offset(ch), &path.render(), msg)?;
        }
        Ok(false)
    }

    fn regex(&self, p: &str) -> Option<Regex> {
        self.regex.borrow_mut().entry(p.to_string()).or_insert_with(|| compile_pattern(p, false)).clone()
    }

    fn string(&self, ch: &Child) -> String {
        self.v.string_value(ch.value, usize::MAX).0
    }

    fn number(&self, ch: &Child) -> Option<f64> {
        std::str::from_utf8(self.v.raw(ch.value)).ok()?.trim().parse().ok()
    }

    fn is_integer(&self, ch: &Child) -> bool {
        ch.kind == ValueKind::Number && self.number(ch).is_some_and(|x| x.fract() == 0.0)
    }

    /// Значение узла как serde_json::Value (для enum/const/uniqueItems). Большие — None.
    fn materialize(&self, ch: &Child) -> Option<Value> {
        if ch.value.len() > 4 << 20 {
            return None;
        }
        serde_json::from_slice(self.v.raw(ch.value)).ok()
    }

    fn quietly<F: FnOnce(&mut Self) -> R<bool>>(&mut self, f: F) -> R<bool> {
        self.quiet += 1;
        let r = f(self);
        self.quiet -= 1;
        r
    }

    /// Проверить узел по схеме. Ok(true) — подходит.
    fn check(&mut self, schema: &Value, ch: &Child, path: &JPath) -> R<bool> {
        self.sink.tick(ch.value.start)?;
        let m = match schema {
            Value::Bool(true) => return Ok(true),
            Value::Bool(false) => {
                return self.fail(ch, path, tr!("значення тут не дозволене схемою", "значение здесь не разрешено схемой", "no value is allowed here by the schema"));
            }
            Value::Object(m) => m,
            _ => return Ok(true),
        };
        let mut ok = true;

        if let Some(Value::String(r)) = m.get("$ref") {
            match self.s.resolve(r) {
                Some(target) => {
                    let target = target.clone();
                    ok &= self.check(&target, ch, path)?;
                }
                None => {
                    ok &= self.fail(
                        ch,
                        path,
                        tr!("не вдалося знайти $ref «{r}» у схемі", "не удалось найти $ref «{r}» в схеме", "could not resolve $ref “{r}” in the schema"),
                    )?;
                }
            }
            // в draft-04…07 соседние с $ref ключи игнорируются
            if !m.contains_key("$defs") && m.keys().all(|k| k == "$ref" || k == "definitions" || k.starts_with("$") || k == "description" || k == "title") {
                return Ok(ok);
            }
        }

        let kind = ch.kind;
        let tname = json_type_name(kind);

        if let Some(t) = m.get("type") {
            let allowed: Vec<&str> = match t {
                Value::String(s) => vec![s.as_str()],
                Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect(),
                _ => vec![],
            };
            if !allowed.is_empty() {
                let fits = allowed.iter().any(|&t| t == tname || (t == "integer" && self.is_integer(ch)) || (t == "number" && kind == ValueKind::Number));
                if !fits {
                    let want = allowed.join(" | ");
                    let shown = if tname == "number" && self.is_integer(ch) { "integer" } else { tname };
                    // при неверном типе остальные проверки только шумят
                    return self.fail(ch, path, tr!("очікувався тип {want}, а тут {shown}", "ожидался тип {want}, а здесь {shown}", "expected type {want}, found {shown}"));
                }
            }
        }

        if let Some(Value::Array(list)) = m.get("enum") {
            match self.materialize(ch) {
                Some(val) if !list.iter().any(|x| json_eq(x, &val)) => {
                    let opts = short_list(list);
                    ok &= self.fail(ch, path, tr!("значення не з переліку: {opts}", "значение не из списка: {opts}", "value is not one of: {opts}"))?;
                }
                _ => {}
            }
        }
        if let Some(c) = m.get("const") {
            if let Some(val) = self.materialize(ch) {
                if !json_eq(c, &val) {
                    let want = short(c);
                    ok &= self.fail(ch, path, tr!("має бути рівно {want}", "должно быть ровно {want}", "must be exactly {want}"))?;
                }
            }
        }

        match kind {
            ValueKind::Number => ok &= self.check_number(m, ch, path)?,
            ValueKind::String => ok &= self.check_string(m, ch, path)?,
            ValueKind::Array => ok &= self.check_array(m, ch, path)?,
            ValueKind::Object => ok &= self.check_object(m, ch, path)?,
            ValueKind::Invalid => {
                ok &= self.fail(ch, path, tr!("пошкоджене значення", "повреждённое значение", "malformed value"))?;
            }
            _ => {}
        }

        if let Some(Value::Array(all)) = m.get("allOf") {
            for s in all {
                ok &= self.check(s, ch, path)?;
            }
        }
        if let Some(Value::Array(any)) = m.get("anyOf") {
            let mut hit = false;
            for s in any {
                if self.quietly(|me| me.check(s, ch, path))? {
                    hit = true;
                    break;
                }
            }
            if !hit {
                ok &= self.fail(ch, path, tr!("не підходить під жоден варіант (anyOf)", "не подходит ни под один вариант (anyOf)", "matches none of the options (anyOf)"))?;
            }
        }
        if let Some(Value::Array(one)) = m.get("oneOf") {
            let mut n = 0;
            for s in one {
                if self.quietly(|me| me.check(s, ch, path))? {
                    n += 1;
                }
            }
            if n != 1 {
                let msg = if n == 0 {
                    tr!("не підходить під жоден варіант (oneOf)", "не подходит ни под один вариант (oneOf)", "matches none of the options (oneOf)")
                } else {
                    tr!("підходить під {n} варіанти, а потрібен рівно один (oneOf)", "подходит под {n} варианта, а нужен ровно один (oneOf)", "matches {n} options, exactly one required (oneOf)")
                };
                ok &= self.fail(ch, path, msg)?;
            }
        }
        if let Some(not) = m.get("not") {
            if self.quietly(|me| me.check(not, ch, path))? {
                ok &= self.fail(ch, path, tr!("значення не повинно підходити під схему «not»", "значение не должно подходить под схему «not»", "value must not match the “not” schema"))?;
            }
        }
        if let Some(cond) = m.get("if") {
            let branch = if self.quietly(|me| me.check(cond, ch, path))? { m.get("then") } else { m.get("else") };
            if let Some(b) = branch {
                ok &= self.check(b, ch, path)?;
            }
        }
        Ok(ok)
    }

    fn check_number(&mut self, m: &serde_json::Map<String, Value>, ch: &Child, path: &JPath) -> R<bool> {
        let Some(x) = self.number(ch) else { return Ok(true) };
        let mut ok = true;
        let num = |k: &str| m.get(k).and_then(|v| v.as_f64());
        let excl_bool = |k: &str| m.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(min) = num("minimum") {
            if x < min || (excl_bool("exclusiveMinimum") && x == min) {
                ok &= self.fail(ch, path, tr!("{x} менше за мінімум {min}", "{x} меньше минимума {min}", "{x} is less than the minimum {min}"))?;
            }
        }
        if let Some(max) = num("maximum") {
            if x > max || (excl_bool("exclusiveMaximum") && x == max) {
                ok &= self.fail(ch, path, tr!("{x} більше за максимум {max}", "{x} больше максимума {max}", "{x} is greater than the maximum {max}"))?;
            }
        }
        if let Some(min) = num("exclusiveMinimum") {
            if x <= min {
                ok &= self.fail(ch, path, tr!("{x} має бути більше {min}", "{x} должно быть больше {min}", "{x} must be greater than {min}"))?;
            }
        }
        if let Some(max) = num("exclusiveMaximum") {
            if x >= max {
                ok &= self.fail(ch, path, tr!("{x} має бути менше {max}", "{x} должно быть меньше {max}", "{x} must be less than {max}"))?;
            }
        }
        if let Some(d) = num("multipleOf").filter(|d| *d > 0.0) {
            let q = x / d;
            if (q - q.round()).abs() > 1e-9 * q.abs().max(1.0) {
                ok &= self.fail(ch, path, tr!("{x} не кратне {d}", "{x} не кратно {d}", "{x} is not a multiple of {d}"))?;
            }
        }
        Ok(ok)
    }

    fn check_string(&mut self, m: &serde_json::Map<String, Value>, ch: &Child, path: &JPath) -> R<bool> {
        let needs = ["minLength", "maxLength", "pattern", "format"].iter().any(|k| m.contains_key(*k));
        if !needs {
            return Ok(true);
        }
        let s = self.string(ch);
        let len = s.chars().count() as u64;
        let mut ok = true;
        if let Some(min) = m.get("minLength").and_then(|v| v.as_u64()) {
            if len < min {
                ok &= self.fail(ch, path, tr!("довжина {len} менша за {min}", "длина {len} меньше {min}", "length {len} is less than {min}"))?;
            }
        }
        if let Some(max) = m.get("maxLength").and_then(|v| v.as_u64()) {
            if len > max {
                ok &= self.fail(ch, path, tr!("довжина {len} більша за {max}", "длина {len} больше {max}", "length {len} is greater than {max}"))?;
            }
        }
        if let Some(Value::String(p)) = m.get("pattern") {
            if let Some(re) = self.regex(p) {
                if !re.is_match(&s) {
                    ok &= self.fail(ch, path, tr!("не відповідає шаблону {p}", "не подходит под шаблон {p}", "does not match the pattern {p}"))?;
                }
            }
        }
        if let Some(Value::String(f)) = m.get("format") {
            if check_format(f, &s) == Some(false) {
                ok &= self.fail(ch, path, tr!("не відповідає формату {f}", "не соответствует формату {f}", "is not a valid {f}"))?;
            }
        }
        Ok(ok)
    }

    fn for_children(&mut self, c: &ContainerInfo, f: &mut dyn FnMut(&mut Self, &Child) -> R) -> R {
        let mut from = 0;
        while from < c.child_count {
            let list = self.v.children(c, from, CHUNK);
            for ch in &list {
                f(self, ch)?;
            }
            if list.len() < CHUNK {
                break;
            }
            from += list.len() as u64;
        }
        Ok(())
    }

    /// Контейнер без подсчёта детей (у маленьких это лишний проход); число — `count`.
    fn light(&self, ch: &Child) -> ContainerInfo {
        if self.v.idx.big_at(ch.value.start).is_some() {
            return self.v.container(ch.value.start);
        }
        let kind = if ch.kind == ValueKind::Object { crate::CKind::Object } else { crate::CKind::Array };
        ContainerInfo { start: ch.value.start, end: ch.value.end, kind, child_count: u64::MAX, truncated: false }
    }

    fn count(&self, c: &ContainerInfo) -> u64 {
        if c.child_count != u64::MAX {
            return c.child_count;
        }
        self.v.container(c.start).child_count
    }

    fn check_array(&mut self, m: &serde_json::Map<String, Value>, ch: &Child, path: &JPath) -> R<bool> {
        let c = self.light(ch);
        let n = if m.contains_key("minItems") || m.contains_key("maxItems") { self.count(&c) } else { 0 };
        let mut ok = true;
        if let Some(min) = m.get("minItems").and_then(|v| v.as_u64()) {
            if n < min {
                ok &= self.fail(ch, path, tr!("елементів {n}, а потрібно не менше {min}", "элементов {n}, а нужно не меньше {min}", "{n} items, at least {min} required"))?;
            }
        }
        if let Some(max) = m.get("maxItems").and_then(|v| v.as_u64()) {
            if n > max {
                ok &= self.fail(ch, path, tr!("елементів {n}, а можна не більше {max}", "элементов {n}, а можно не больше {max}", "{n} items, at most {max} allowed"))?;
            }
        }
        // кортеж: prefixItems (2020-12) или items-массив (старые версии)
        let (prefix, rest): (Vec<Value>, Option<Value>) = match (m.get("prefixItems"), m.get("items")) {
            (Some(Value::Array(p)), items) => (p.clone(), items.cloned()),
            (None, Some(Value::Array(p))) => (p.clone(), m.get("additionalItems").cloned()),
            (None, Some(items)) => (Vec::new(), Some(items.clone())),
            _ => (Vec::new(), None),
        };
        let contains = m.get("contains").cloned();
        let unique = m.get("uniqueItems").and_then(|v| v.as_bool()).unwrap_or(false);
        if !prefix.is_empty() || rest.is_some() || contains.is_some() || unique {
            let mut found = 0u64;
            let mut seen: HashSet<String> = HashSet::new();
            let mut dup: Option<(u64, Child)> = None;
            let mut sub_ok = true;
            self.for_children(&c, &mut |me, it| {
                let p = JPath { up: Some(path), seg: Seg::Index(it.index) };
                let sch = prefix.get(it.index as usize).or(rest.as_ref());
                if let Some(s) = sch {
                    sub_ok &= me.check(s, it, &p)?;
                }
                if let Some(cs) = &contains {
                    if me.quietly(|me| me.check(cs, it, &p))? {
                        found += 1;
                    }
                }
                if unique && dup.is_none() {
                    if let Some(val) = me.materialize(it) {
                        if !seen.insert(val.to_string()) {
                            dup = Some((it.index, it.clone()));
                        }
                    }
                }
                Ok(())
            })?;
            ok &= sub_ok;
            if let Some((i, it)) = dup {
                let p = JPath { up: Some(path), seg: Seg::Index(i) };
                ok &= self.fail(&it, &p, tr!("елементи масиву мають бути унікальні, а цей повторюється", "элементы массива должны быть уникальны, а этот повторяется", "array items must be unique, this one repeats"))?;
            }
            if contains.is_some() {
                let min = m.get("minContains").and_then(|v| v.as_u64()).unwrap_or(1);
                let max = m.get("maxContains").and_then(|v| v.as_u64());
                if found < min || max.is_some_and(|x| found > x) {
                    ok &= self.fail(ch, path, tr!("підходящих елементів (contains): {found}", "подходящих элементов (contains): {found}", "matching items (contains): {found}"))?;
                }
            }
        }
        Ok(ok)
    }

    fn check_object(&mut self, m: &serde_json::Map<String, Value>, ch: &Child, path: &JPath) -> R<bool> {
        let c = self.light(ch);
        let n = if m.contains_key("minProperties") || m.contains_key("maxProperties") { self.count(&c) } else { 0 };
        let mut ok = true;
        if let Some(min) = m.get("minProperties").and_then(|v| v.as_u64()) {
            if n < min {
                ok &= self.fail(ch, path, tr!("полів {n}, а потрібно не менше {min}", "полей {n}, а нужно не меньше {min}", "{n} properties, at least {min} required"))?;
            }
        }
        if let Some(max) = m.get("maxProperties").and_then(|v| v.as_u64()) {
            if n > max {
                ok &= self.fail(ch, path, tr!("полів {n}, а можна не більше {max}", "полей {n}, а можно не больше {max}", "{n} properties, at most {max} allowed"))?;
            }
        }
        let props = m.get("properties").and_then(|v| v.as_object());
        let pattern_props: Vec<(Option<Regex>, &Value)> = m
            .get("patternProperties")
            .and_then(|v| v.as_object())
            .map(|o| o.iter().map(|(k, s)| (self.regex(k), s)).collect())
            .unwrap_or_default();
        let additional = m.get("additionalProperties");
        let names = m.get("propertyNames");
        let required: Vec<&str> = m.get("required").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        let dep_req = m.get("dependentRequired").and_then(|v| v.as_object());
        let deps = m.get("dependencies").and_then(|v| v.as_object());
        let dep_schemas = m.get("dependentSchemas").and_then(|v| v.as_object());
        let need_keys = !required.is_empty() || dep_req.is_some() || deps.is_some() || dep_schemas.is_some();
        let walk = props.is_some() || !pattern_props.is_empty() || additional.is_some() || names.is_some() || need_keys;
        if !walk {
            return Ok(ok);
        }
        let mut present: HashSet<String> = HashSet::new();
        let mut sub_ok = true;
        self.for_children(&c, &mut |me, it| {
            let Some(k) = it.key.map(|k| me.v.string_value(k, usize::MAX).0) else { return Ok(()) };
            let p = JPath { up: Some(path), seg: Seg::Key(&k) };
            let mut matched = false;
            if let Some(s) = props.and_then(|pr| pr.get(&k)) {
                matched = true;
                sub_ok &= me.check(s, it, &p)?;
            }
            for (re, s) in &pattern_props {
                if re.as_ref().is_some_and(|r| r.is_match(&k)) {
                    matched = true;
                    sub_ok &= me.check(s, it, &p)?;
                }
            }
            if !matched {
                match additional {
                    Some(Value::Bool(false)) => {
                        sub_ok &= me.fail(it, &p, tr!("зайве поле «{k}» (additionalProperties: false)", "лишнее поле «{k}» (additionalProperties: false)", "unexpected property “{k}” (additionalProperties: false)"))?;
                    }
                    Some(s @ Value::Object(_)) => sub_ok &= me.check(s, it, &p)?,
                    _ => {}
                }
            }
            if let Some(ns) = names {
                // имя проверяем как строку: подставляем схему к ключу
                if let Some(kspan) = it.key {
                    let kc = Child { index: it.index, key: None, value: kspan, kind: ValueKind::String };
                    if !me.quietly(|me| me.check(ns, &kc, &p))? {
                        sub_ok &= me.fail(it, &p, tr!("недопустиме ім'я поля «{k}» (propertyNames)", "недопустимое имя поля «{k}» (propertyNames)", "invalid property name “{k}” (propertyNames)"))?;
                    }
                }
            }
            if need_keys {
                present.insert(k);
            }
            Ok(())
        })?;
        ok &= sub_ok;
        for r in &required {
            if !present.contains(*r) {
                ok &= self.fail(ch, path, tr!("немає обов'язкового поля «{r}»", "нет обязательного поля «{r}»", "missing required property “{r}”"))?;
            }
        }
        let mut dep_lists: Vec<(&String, &Value)> = Vec::new();
        if let Some(d) = dep_req {
            dep_lists.extend(d.iter());
        }
        if let Some(d) = deps {
            dep_lists.extend(d.iter().filter(|(_, v)| v.is_array()));
        }
        for (k, list) in dep_lists {
            if !present.contains(k) {
                continue;
            }
            for r in list.as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                if !present.contains(r) {
                    ok &= self.fail(ch, path, tr!("є поле «{k}», тому потрібне й «{r}»", "есть поле «{k}», поэтому нужно и «{r}»", "“{k}” is present, so “{r}” is required"))?;
                }
            }
        }
        let mut dep_s: Vec<(&String, &Value)> = Vec::new();
        if let Some(d) = dep_schemas {
            dep_s.extend(d.iter());
        }
        if let Some(d) = deps {
            dep_s.extend(d.iter().filter(|(_, v)| v.is_object() || v.is_boolean()));
        }
        for (k, s) in dep_s {
            if present.contains(k) {
                ok &= self.check(s, ch, path)?;
            }
        }
        Ok(ok)
    }
}

/// Равенство значений JSON с числами по значению (1 == 1.0).
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| json_eq(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w))),
        _ => a == b,
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 60 { s.chars().take(60).collect::<String>() + "…" } else { s }
}

fn short_list(list: &[Value]) -> String {
    let mut s: Vec<String> = list.iter().take(8).map(short).collect();
    if list.len() > 8 {
        s.push("…".into());
    }
    s.join(", ")
}
