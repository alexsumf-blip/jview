//! JNI-мост: функции для класса `com.jview.app.Native`.
//!
//! Документ хранится в таблице сессий; Kotlin получает числовой номер.
//! Узел дерева передаётся как LongArray:
//!   значение: [0, index, keyStart, keyEnd, valStart, valEnd, kind, inArray] (keyStart = -1, если ключа нет)
//!   диапазон: [1, containerStart (-1 — корень документа), from, to]
#![cfg(unix)]

use jni::JNIEnv;
use jni::objects::{JClass, JLongArray, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jlongArray, jstring};
use jview_core::diff;
use jview_core::outline::{self, Node};
use jview_core::{search, Child, Document, HitPlace, OpenOptions, Phase, Scope, SearchEnd, SearchOptions, Span, ValueKind, View};
use std::collections::HashMap;
use std::fs::File;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

struct Session {
    doc: Document,
    hits: Mutex<Vec<search::Hit>>,
    /// Последнее сравнение: второй документ и отличия.
    diff: Mutex<Option<Arc<(Document, Vec<diff::Diff>, String)>>>,
    /// Последняя проверка по схеме: проблемы и итог.
    problems: Mutex<Option<Arc<(Vec<jview_core::validate::Problem>, String)>>>,
    /// Открытая таблица (окно «Таблица»).
    table: Mutex<Option<jview_core::table::Table>>,
}

static SESSIONS: LazyLock<Mutex<HashMap<i64, Arc<Session>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT: AtomicI64 = AtomicI64::new(1);

fn session(h: jlong) -> Option<Arc<Session>> {
    SESSIONS.lock().unwrap().get(&h).cloned()
}

// ---------- кодирование узлов ----------
fn kind_code(k: ValueKind) -> i64 {
    match k {
        ValueKind::Object => 0,
        ValueKind::Array => 1,
        ValueKind::String => 2,
        ValueKind::Number => 3,
        ValueKind::Bool => 4,
        ValueKind::Null => 5,
        ValueKind::Invalid => 6,
        ValueKind::Element => 7,
        ValueKind::Attribute => 8,
        ValueKind::Text => 9,
        ValueKind::Comment => 10,
        ValueKind::CData => 11,
        ValueKind::Pi => 12,
    }
}

fn kind_from(c: i64) -> ValueKind {
    match c {
        0 => ValueKind::Object,
        1 => ValueKind::Array,
        2 => ValueKind::String,
        3 => ValueKind::Number,
        4 => ValueKind::Bool,
        5 => ValueKind::Null,
        7 => ValueKind::Element,
        8 => ValueKind::Attribute,
        9 => ValueKind::Text,
        10 => ValueKind::Comment,
        11 => ValueKind::CData,
        12 => ValueKind::Pi,
        _ => ValueKind::Invalid,
    }
}

fn encode(n: &Node) -> Vec<i64> {
    match n {
        Node::Value { child, in_array } => {
            let (ks, ke) = child.key.map_or((-1, -1), |k| (k.start as i64, k.end as i64));
            vec![0, child.index as i64, ks, ke, child.value.start as i64, child.value.end as i64, kind_code(child.kind), *in_array as i64]
        }
        Node::Group { container, from, to } => {
            let start = if container.kind == jview_core::CKind::Document { -1 } else { container.start as i64 };
            vec![1, start, *from as i64, *to as i64]
        }
    }
}

fn decode(v: &View, n: &[i64]) -> Option<Node> {
    match *n.first()? {
        0 if n.len() >= 8 => Some(Node::Value {
            child: Child {
                index: n[1] as u64,
                key: if n[2] >= 0 { Some(Span { start: n[2] as u64, end: n[3] as u64 }) } else { None },
                value: Span { start: n[4] as u64, end: n[5] as u64 },
                kind: kind_from(n[6]),
            },
            in_array: n[7] != 0,
        }),
        1 if n.len() >= 4 => {
            let c = if n[1] < 0 { v.root() } else { v.container(n[1] as u64) };
            Some(Node::Group { container: c, from: n[2] as u64, to: n[3] as u64 })
        }
        _ => None,
    }
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// [{"n":[...],"l":"подпись","k":true}, ...]
fn nodes_json(v: &View, nodes: &[Node]) -> String {
    let mut out = String::from("[");
    for (i, n) in nodes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"n\":[");
        let enc = encode(n);
        out.push_str(&enc.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","));
        out.push_str("],\"l\":");
        json_str(&mut out, &outline::label(v, n));
        out.push_str(",\"k\":");
        out.push_str(if outline::has_children(v, n) { "true" } else { "false" });
        out.push('}');
    }
    out.push(']');
    out
}

// ---------- помощники JNI ----------
fn jstr(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(|x| x.into())
}

fn ret_str(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s).map(|x| x.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn throw(env: &mut JNIEnv, msg: &str) {
    let _ = env.throw_new("java/lang/RuntimeException", msg);
}

fn read_longs(env: &mut JNIEnv, arr: &JLongArray) -> Vec<i64> {
    if arr.is_null() {
        return vec![];
    }
    let n = env.get_array_length(arr).unwrap_or(0) as usize;
    let mut buf = vec![0i64; n];
    let _ = env.get_long_array_region(arr, 0, &mut buf);
    buf
}

fn with_node<R>(env: &mut JNIEnv, h: jlong, node: &JLongArray, f: impl FnOnce(&View, &Node) -> R) -> Option<R> {
    let s = session(h)?;
    let raw = read_longs(env, node);
    let v = s.doc.view();
    let n = decode(&v, &raw)?;
    Some(f(&v, &n))
}

fn call_progress(env: &mut JNIEnv, listener: &JObject, phase: i32, done: u64, total: u64) -> bool {
    if listener.is_null() {
        return true;
    }
    let r = env.call_method(listener, "onProgress", "(IJJ)Z", &[JValue::Int(phase), JValue::Long(done as i64), JValue::Long(total as i64)]);
    match r.and_then(|v| v.z()) {
        Ok(go) => go,
        Err(_) => {
            let _ = env.exception_clear();
            true
        }
    }
}

// ---------- открытие / закрытие ----------

/// Открывает документ из дескриптора `fd` (владение переходит к нам).
/// Возвращает номер сессии; при ошибке бросает RuntimeException.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_open<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    fd: jint,
    name: JString<'l>,
    temp_dir: JString<'l>,
    encoding: JString<'l>,
    zip_entry: JString<'l>,
    listener: JObject<'l>,
) -> jlong {
    let name = jstr(&mut env, &name).unwrap_or_default();
    let zip_entry = jstr(&mut env, &zip_entry).filter(|s| !s.is_empty());
    let temp = jstr(&mut env, &temp_dir);
    let enc = jstr(&mut env, &encoding).filter(|s| !s.is_empty());
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let opts = OpenOptions { encoding: enc, temp_dir: temp.map(Into::into), zip_entry };
    let r = Document::open_file(file, Path::new(&name), &opts, &mut |ph, d, t| {
        let code = match ph {
            Phase::Detecting => 0,
            Phase::Decoding => 1,
            Phase::Indexing => 2,
            Phase::Unpacking => 8,
            Phase::Converting => 11,
            Phase::Repairing => 12,
        };
        call_progress(&mut env, &listener, code, d, t)
    });
    match r {
        Ok(doc) => {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            SESSIONS.lock().unwrap().insert(id, Arc::new(Session { doc, hits: Mutex::new(Vec::new()), table: Mutex::new(None), diff: Mutex::new(None), problems: Mutex::new(None) }));
            id
        }
        // в ZIP несколько файлов: особое сообщение, Kotlin покажет выбор
        Err(jview_core::OpenError::ChooseEntry(list)) => {
            throw(&mut env, &format!("\u{1}ZIP\n{}", list.join("\n")));
            0
        }
        Err(e) => {
            throw(&mut env, &e.to_string());
            0
        }
    }
}

/// Проверить открытый документ по схеме из файла `fd` (отсоединённый дескриптор).
/// Возвращает число проблем; итог — `validateSummary`, строки — `problemRow`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_validate<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, fd: jint, listener: JObject<'l>) -> jint {
    use std::io::Read;
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return 0 };
    let mut bytes = Vec::new();
    if let Err(e) = file.read_to_end(&mut bytes) {
        throw(&mut env, &e.to_string());
        return 0;
    }
    let schema = match jview_core::validate::Schema::from_bytes(&bytes) {
        Ok(x) => x,
        Err(e) => {
            throw(&mut env, &e);
            return 0;
        }
    };
    match jview_core::validate::validate(&s.doc.view(), &schema, 100_000, &mut |d, t| call_progress(&mut env, &listener, 7, d, t)) {
        Ok(rep) => {
            let n = rep.problems.len() as jint;
            let summary = jview_core::validate::summary(&rep);
            *s.problems.lock().unwrap() = Some(Arc::new((rep.problems, summary)));
            n
        }
        Err(_) => {
            throw(&mut env, "cancelled");
            0
        }
    }
}

/// Создать схему по документу (JSON Schema или XSD) и записать её в fd.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_makeSchema<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, fd: jint, title: JString<'l>, listener: JObject<'l>) {
    use std::io::Write;
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return };
    let title: String = env.get_string(&title).map(|t| t.into()).unwrap_or_default();
    match jview_core::infer::infer(&s.doc.view(), &title, &mut |d, t| call_progress(&mut env, &listener, 8, d, t)) {
        Ok(text) => {
            if let Err(e) = file.write_all(text.as_bytes()).and_then(|_| file.flush()) {
                throw(&mut env, &e.to_string());
            }
        }
        Err(_) => throw(&mut env, "cancelled"),
    }
}

/// Имя файла схемы для документа: data.json -> data.schema.json, cat.xml -> cat.xsd.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_schemaName<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, name: JString<'l>, xml: jboolean) -> jstring {
    let name: String = env.get_string(&name).map(|t| t.into()).unwrap_or_default();
    let n = jview_core::infer::suggested_name(&name, xml != 0);
    ret_str(&mut env, &n)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_validateSummary<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let t = session(h).and_then(|s| s.problems.lock().unwrap().as_ref().map(|p| p.1.clone())).unwrap_or_default();
    ret_str(&mut env, &t)
}

/// {"path":"…","message":"…","offset":123}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_problemRow<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jint) -> jstring {
    let Some(s) = session(h) else { return ret_str(&mut env, "{}") };
    let ps = s.problems.lock().unwrap().clone();
    let Some(p) = ps.as_ref().and_then(|ps| ps.0.get(i.max(0) as usize)) else { return ret_str(&mut env, "{}") };
    let mut out = String::from("{\"path\":");
    json_str(&mut out, &p.path);
    out.push_str(",\"message\":");
    json_str(&mut out, &p.message);
    out.push_str(&format!(",\"offset\":{}}}", p.offset));
    ret_str(&mut env, &out)
}

/// Сравнить открытый документ с файлом `fd` (отсоединённый дескриптор).
/// Возвращает число отличий; итог — `diffSummary`, строки — `diffRow`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_diff<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    fd: jint,
    name: JString<'l>,
    temp_dir: JString<'l>,
    listener: JObject<'l>,
) -> jint {
    let name = jstr(&mut env, &name).unwrap_or_default();
    let temp = jstr(&mut env, &temp_dir);
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return 0 };
    let opts = OpenOptions { encoding: None, temp_dir: temp.map(Into::into), ..Default::default() };
    let right = match Document::open_file(file, Path::new(&name), &opts, &mut |_, d, t| call_progress(&mut env, &listener, 0, d, t)) {
        Ok(d) => d,
        Err(e) => {
            throw(&mut env, &e.to_string());
            return 0;
        }
    };
    let r = diff::diff(&s.doc.view(), &right.view(), &diff::DiffOptions { max: 20_000 }, &mut |d, t| call_progress(&mut env, &listener, 1, d, t));
    match r {
        Ok(res) => {
            let n = res.diffs.len() as jint;
            let summary = diff::summary(&res);
            *s.diff.lock().unwrap() = Some(Arc::new((right, res.diffs, summary)));
            n
        }
        Err(_) => {
            throw(&mut env, "cancelled");
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_diffSummary<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let t = session(h).and_then(|s| s.diff.lock().unwrap().as_ref().map(|d| d.2.clone())).unwrap_or_default();
    ret_str(&mut env, &t)
}

/// Строка списка: {"sign":"≠","path":"…","text":"было → стало","left":123}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_diffRow<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jint) -> jstring {
    let Some(s) = session(h) else { return ret_str(&mut env, "{}") };
    let dv = s.diff.lock().unwrap().clone();
    let Some(d) = dv.as_ref().and_then(|dv| dv.1.get(i.max(0) as usize)) else { return ret_str(&mut env, "{}") };
    let text = match d.kind {
        diff::DiffKind::Added => d.right_text.clone(),
        diff::DiffKind::Removed => d.left_text.clone(),
        diff::DiffKind::Changed => format!("{}  →  {}", d.left_text, d.right_text),
    };
    let mut out = String::from("{\"sign\":");
    json_str(&mut out, diff::sign(d.kind));
    out.push_str(",\"path\":");
    json_str(&mut out, &d.path);
    out.push_str(",\"text\":");
    json_str(&mut out, &text);
    out.push_str(&format!(",\"left\":{}}}", d.left));
    ret_str(&mut env, &out)
}

/// Полные значения отличия в обоих файлах (для окна подробностей).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_diffDetail<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jint, max: jint) -> jstring {
    let Some(s) = session(h) else { return ret_str(&mut env, "") };
    let dv = s.diff.lock().unwrap().clone();
    let Some(dv) = dv else { return ret_str(&mut env, "") };
    let Some(d) = dv.1.get(i.max(0) as usize) else { return ret_str(&mut env, "") };
    let at = |doc: &Document, off: u64| -> String {
        let v = doc.view();
        match v.locate(off).path.last() {
            Some(ch) => outline::value_text(&v, &Node::Value { child: ch.clone(), in_array: false }, max.max(1024) as usize),
            None => String::new(),
        }
    };
    let none = jview_core::tr!("(немає)", "(нет)", "(none)");
    let left = if d.kind == diff::DiffKind::Added { none.clone() } else { at(&s.doc, d.left) };
    let right = match d.right {
        Some(off) => at(&dv.0, off),
        None => none,
    };
    let first = s.doc.path.display().to_string();
    let second = dv.0.path.display().to_string();
    let t = format!("{} {}\n\n── {first} ──\n{left}\n\n── {second} ──\n{right}\n", diff::sign(d.kind), d.path);
    ret_str(&mut env, &t)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_close<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) {
    SESSIONS.lock().unwrap().remove(&h);
}

/// {"encoding":"UTF-8","size":123,"count":1,"multi":false,"error":null,"errorOffset":-1}
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_info<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let Some(s) = session(h) else { return ret_str(&mut env, "{}") };
    let d = &s.doc;
    let mut out = String::from("{\"encoding\":");
    json_str(&mut out, &d.encoding.encoding.name());
    out.push_str(",\"packed\":");
    match &d.packed {
        Some(p) => json_str(&mut out, p),
        None => out.push_str("null"),
    }
    out.push_str(&format!(
        ",\"size\":{},\"count\":{},\"multi\":{},\"format\":\"{}\",",
        d.file_size,
        d.index.root.child_count,
        d.is_multi_root(),
        d.format_name()
    ));
    // исправленные ошибки: сколько, список, где первое (в показанном тексте)
    out.push_str(&format!("\"repairs\":{},\"repairAt\":{},\"repairsText\":", d.repairs.len(), d.repairs.first().map_or(-1, |f| f.at as i64)));
    json_str(&mut out, &d.repairs_text(300));
    out.push(',');
    match (&d.index.error, d.error_context()) {
        (Some(e), Some(c)) => {
            out.push_str("\"error\":");
            json_str(&mut out, &e.message);
            out.push_str(&format!(",\"errorOffset\":{},\"errorLine\":{},\"errorCol\":{},\"errorContext\":", e.offset, c.line, c.col));
            json_str(&mut out, &c.snippet);
            out.push('}');
        }
        _ => out.push_str("\"error\":null,\"errorOffset\":-1}"),
    }
    ret_str(&mut env, &out)
}

/// Язык сообщений ядра: "uk", "ru", "en" (иначе — английский).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_setLanguage<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, code: JString<'l>) {
    let code = jstr(&mut env, &code).unwrap_or_default();
    jview_core::i18n::set_lang(jview_core::i18n::Lang::from_system(&code));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_version<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    ret_str(&mut env, jview_core::version())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_encodings<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    ret_str(&mut env, &jview_core::encoding::COMMON_LABELS.join("\n"))
}

// ---------- дерево ----------
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_top<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let Some(s) = session(h) else { return ret_str(&mut env, "[]") };
    let v = s.doc.view();
    let json = nodes_json(&v, &outline::top_level(&v));
    ret_str(&mut env, &json)
}

/// Номер узла верхнего уровня, который раскрыть сразу (-1 — никакой).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_mainRoot<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jint {
    session(h)
        .and_then(|s| {
            let v = s.doc.view();
            outline::main_root(&v, &outline::top_level(&v))
        })
        .map_or(-1, |i| i as jint)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_expand<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jstring {
    let json = with_node(&mut env, h, &node, |v, n| nodes_json(v, &outline::expand(v, n))).unwrap_or_else(|| "[]".into());
    ret_str(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_value<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    node: JLongArray<'l>,
    max_bytes: jint,
    decode_unicode: jboolean,
) -> jstring {
    let decode = decode_unicode != 0;
    let t = with_node(&mut env, h, &node, |v, n| outline::value_text_ex(v, n, max_bytes.max(1024) as usize, decode)).unwrap_or_default();
    ret_str(&mut env, &t)
}

/// Значение для копирования; null, если слишком большое.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_copyValue<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>, max_bytes: jint) -> jstring {
    match with_node(&mut env, h, &node, |v, n| outline::copy_text(v, n, max_bytes.max(0) as usize)).flatten() {
        Some(t) => ret_str(&mut env, &t),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_path<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jstring {
    let t = with_node(&mut env, h, &node, outline::node_path).unwrap_or_default();
    ret_str(&mut env, &t)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_describe<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jstring {
    let t = with_node(&mut env, h, &node, outline::describe).unwrap_or_default();
    ret_str(&mut env, &t)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_key<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jstring {
    let t = with_node(&mut env, h, &node, outline::key_text).flatten().unwrap_or_default();
    ret_str(&mut env, &t)
}

fn ret_positions(env: &mut JNIEnv, pos: Vec<usize>) -> jlongArray {
    let pos: Vec<i64> = pos.into_iter().map(|p| p as i64).collect();
    match env.new_long_array(pos.len() as i32) {
        Ok(arr) => {
            let _ = env.set_long_array_region(&arr, 0, &pos);
            arr.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

/// Позиции в дереве до последнего элемента (последняя строка NDJSON и т.п.).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_endPositions<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jlongArray {
    let pos = session(h).map(|s| outline::end_positions(&s.doc.view())).unwrap_or_default();
    ret_positions(&mut env, pos)
}

/// Смещение узла (чтобы найти его снова после повторного открытия), -1 — нет.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_nodeOffset<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jlong {
    with_node(&mut env, h, &node, outline::node_offset).flatten().map_or(-1, |o| o as jlong)
}

/// Изменился ли файл с момента открытия. `fd` — свежий дескриптор того же файла,
/// он остаётся открытым. 0 — нет, 1 — дописан в конец, 2 — перезаписан, 3 — недоступен.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_changed<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, fd: jint) -> jint {
    use jview_core::watch::Change;
    let Some(s) = session(h) else { return 0 };
    let Some(stamp) = &s.doc.stamp else { return 0 };
    let f = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(fd) });
    match stamp.check(&f) {
        Change::Same => 0,
        Change::Appended => 1,
        Change::Rewritten => 2,
        Change::Gone => 3,
    }
}

/// Позиции в дереве (от верхнего уровня) до узла со смещением `offset`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_positions<'l>(env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, offset: jlong) -> jlongArray {
    let pos: Vec<i64> = session(h)
        .map(|s| outline::reveal_positions(&s.doc.view(), offset.max(0) as u64).into_iter().map(|p| p as i64).collect())
        .unwrap_or_default();
    match env.new_long_array(pos.len() as i32) {
        Ok(arr) => {
            let _ = env.set_long_array_region(&arr, 0, &pos);
            arr.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

// ---------- поиск ----------

/// flags: 1 — regex, 2 — учитывать регистр, 4 — целое слово.
/// scope: 0 — везде, 1 — ключи, 2 — значения, 3 — запрос JSONPath / XPath.
/// Возвращает 0 — готово, 1 — достигнут лимит, 2 — отменено. Ошибка запроса — исключение.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_search<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    pattern: JString<'l>,
    flags: jint,
    scope: jint,
    max_results: jint,
    listener: JObject<'l>,
) -> jint {
    let Some(s) = session(h) else { return 2 };
    let pattern = jstr(&mut env, &pattern).unwrap_or_default();
    let opts = SearchOptions {
        pattern,
        regex: flags & 1 != 0,
        case_sensitive: flags & 2 != 0,
        whole_word: flags & 4 != 0,
        scope: match scope {
            1 => Scope::Keys,
            2 => Scope::Values,
            3 => Scope::Query,
            _ => Scope::All,
        },
        max_results: max_results.max(1) as usize,
    };
    if let Err(e) = search::check(&opts, s.doc.index.xml) {
        throw(&mut env, &format!("Ошибка в запросе: {e}"));
        return 2;
    }
    s.hits.lock().unwrap().clear();
    let v = s.doc.view();
    let hits = &s.hits;
    let r = search::search(&v, &opts, 0, &mut |d, t| call_progress(&mut env, &listener, 3, d, t), &mut |hit| hits.lock().unwrap().push(hit));
    match r {
        Ok(SearchEnd::Finished) => 0,
        Ok(SearchEnd::Limit(_)) => 1,
        Ok(SearchEnd::Cancelled) => 2,
        Err(e) => {
            throw(&mut env, &e);
            2
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_hitCount<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jint {
    session(h).map_or(0, |s| s.hits.lock().unwrap().len() as jint)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_hitOffset<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jint) -> jlong {
    session(h).and_then(|s| s.hits.lock().unwrap().get(i as usize).map(|x| x.offset as jlong)).unwrap_or(-1)
}

/// "путь\tзначение" для строки списка результатов.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_hitRow<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jint) -> jstring {
    let row = session(h).and_then(|s| {
        let hit = s.hits.lock().unwrap().get(i as usize).cloned()?;
        let v = s.doc.view();
        let loc = hit.location.clone().unwrap_or_else(|| v.locate(hit.offset));
        let path = v.path_string(&loc.path);
        let preview = match (loc.place, loc.path.last()) {
            (HitPlace::Key, Some(ch)) => format!("{}: {}", v.key_text(ch).unwrap_or_default(), v.preview(ch, 120)),
            (_, Some(ch)) => v.preview(ch, 120),
            _ => String::new(),
        };
        Some(format!("{path}\t{}", preview.replace(['\t', '\n', '\r'], " ")))
    });
    ret_str(&mut env, &row.unwrap_or_default())
}

// ---------- сохранение в файл ----------

/// Сохранить документ (node = null) или узел в файл `fd` (владение переходит к нам).
/// mode: 0 — с отступами, 1 — сжато, 2 — как в файле.
/// Возвращает 0 — готово, 1 — отменено; ошибка записи — исключение.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_export<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    node: JLongArray<'l>,
    mode: jint,
    fd: jint,
    listener: JObject<'l>,
) -> jint {
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else {
        throw(&mut env, "no document");
        return 1;
    };
    let mode = jview_core::export::ExportMode::from_code(mode);
    let v = s.doc.view();
    let raw = read_longs(&mut env, &node);
    let n = if raw.is_empty() { None } else { decode(&v, &raw) };
    let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
    let r = {
        let mut progress = |d: u64, t: u64| call_progress(&mut env, &listener, 5, d, t);
        match &n {
            Some(n) => jview_core::export::export_node(&v, n, mode, &mut w, &mut progress),
            None => jview_core::export::export_document(&v, mode, &mut w, &mut progress),
        }
    };
    let r = r.and_then(|done| std::io::Write::flush(&mut w).map(|_| done)).and_then(|done| {
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all().or(Ok::<(), std::io::Error>(()))?;
        Ok(done)
    });
    match r {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            throw(&mut env, &e.to_string());
            1
        }
    }
}

/// Имя файла по умолчанию: «data.pretty.json», «data.min.json»…
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_suggestedName<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, name: JString<'l>, mode: jint, xml: jni::sys::jboolean) -> jstring {
    let name = jstr(&mut env, &name).unwrap_or_default();
    let t = jview_core::export::suggested_name(&name, jview_core::export::ExportMode::from_code(mode), xml != 0);
    ret_str(&mut env, &t)
}

// ---------- статистика ----------

/// Отчёт о файле (текст на языке интерфейса); null — отменено. Прогресс с phase = 6.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_stats<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, listener: JObject<'l>) -> jstring {
    let Some(s) = session(h) else { return std::ptr::null_mut() };
    let st = jview_core::stats::compute(&s.doc.view(), &mut |d, t| call_progress(&mut env, &listener, 6, d, t));
    match st {
        Some(st) => ret_str(&mut env, &jview_core::stats::report(&st)),
        None => std::ptr::null_mut(),
    }
}

// ---------- закладки и история ----------

/// Путь узла, значение которого начинается в `offset` ("$.users[5].name").
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_pathAt<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, offset: jlong) -> jstring {
    let t = session(h)
        .filter(|s| offset >= 0 && (offset as u64) < s.doc.index.limit)
        .map(|s| jview_core::nav::path_at(&s.doc.view(), offset as u64))
        .unwrap_or_default();
    ret_str(&mut env, &t)
}

// ---------- таблица ----------

/// Подготовить таблицу для узла (node = null — весь документ NDJSON).
/// Возвращает число строк или -1, если узел не похож на таблицу.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_tableOpen<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jlong {
    let Some(s) = session(h) else { return -1 };
    let v = s.doc.view();
    let raw = read_longs(&mut env, &node);
    let t = match decode(&v, &raw) {
        Some(n) => jview_core::table::Table::for_node(&v, &n),
        None => jview_core::table::Table::for_document(&v),
    };
    let rows = t.as_ref().map_or(-1, |t| t.rows() as jlong);
    *s.table.lock().unwrap() = t;
    rows
}

/// Заголовки колонок через \t.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_tableColumns<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let t = session(h)
        .and_then(|s| s.table.lock().unwrap().as_ref().map(|t| t.columns.iter().map(|c| c.name.replace(['\t', '\n'], " ")).collect::<Vec<_>>().join("\t")))
        .unwrap_or_default();
    ret_str(&mut env, &t)
}

/// Строки [first, first+n): ячейки через \t, строки через \n.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_tableRows<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, first: jlong, n: jint, max_chars: jint) -> jstring {
    let t = session(h)
        .and_then(|s| {
            let g = s.table.lock().unwrap();
            let t = g.as_ref()?;
            let v = s.doc.view();
            let rows = t.row_children(&v, first.max(0) as u64, n.max(0) as usize);
            Some(
                rows.iter()
                    .map(|r| t.cells(&v, r, max_chars.max(1) as usize).iter().map(|c| c.replace(['\t', '\n', '\r'], " ")).collect::<Vec<_>>().join("\t"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        })
        .unwrap_or_default();
    ret_str(&mut env, &t)
}

/// Смещение строки в документе (чтобы показать её в дереве); -1 — нет.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_tableRowOffset<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, i: jlong) -> jlong {
    session(h)
        .and_then(|s| {
            let g = s.table.lock().unwrap();
            g.as_ref()?.row_offset(&s.doc.view(), i.max(0) as u64).map(|o| o as jlong)
        })
        .unwrap_or(-1)
}

/// Выгрузить таблицу в CSV в fd (владение переходит к нам). sep — код символа
/// разделителя, bom — с UTF-8 BOM (для Excel). 0 — готово, 1 — отменено; ошибка — исключение.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_tableCsv<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, fd: jint, sep: jint, bom: jni::sys::jboolean, listener: JObject<'l>) -> jint {
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return 1 };
    let Some(t) = s.table.lock().unwrap().clone() else { return 1 };
    let v = s.doc.view();
    let r = t.export_csv(&v, sep as u8, bom != 0, &mut file, &mut |d, tot| call_progress(&mut env, &listener, 7, d, tot));
    match r {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            throw(&mut env, &e.to_string());
            1
        }
    }
}

// ---------- правка ----------

/// null — документ можно править, иначе причина.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_editCheck<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong) -> jstring {
    let Some(s) = session(h) else { return std::ptr::null_mut() };
    match jview_core::edit::check_document(&s.doc) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => ret_str(&mut env, &e),
    }
}

/// {"text":"…","raw":true,"name":"…"|null,"canDelete":true,"tooLarge":"…"|null}; ошибка — исключение.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_editBegin<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>) -> jstring {
    match with_node(&mut env, h, &node, jview_core::edit::begin) {
        Some(Ok(e)) => {
            let mut out = String::from("{\"text\":");
            json_str(&mut out, &e.text);
            out.push_str(&format!(",\"raw\":{},\"canDelete\":{},\"name\":", e.raw, e.can_delete));
            match &e.name {
                Some(n) => json_str(&mut out, n),
                None => out.push_str("null"),
            }
            out.push_str(",\"tooLarge\":");
            match &e.too_large {
                Some(n) => json_str(&mut out, n),
                None => out.push_str("null"),
            }
            out.push('}');
            ret_str(&mut env, &out)
        }
        Some(Err(e)) => {
            throw(&mut env, &e);
            std::ptr::null_mut()
        }
        None => std::ptr::null_mut(),
    }
}

/// Правка узла: op 0 — новое значение, 1 — новое имя, 2 — удалить. Возвращает правку (байты).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_editMake<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    node: JLongArray<'l>,
    op: jint,
    text: JString<'l>,
    raw: jboolean,
) -> jni::sys::jbyteArray {
    let text = jstr(&mut env, &text).unwrap_or_default();
    let r = with_node(&mut env, h, &node, |v, n| match op {
        0 => jview_core::edit::set_value(v, n, &text, raw != 0),
        1 => jview_core::edit::rename(v, n, text.trim()),
        _ => jview_core::edit::delete(v, n),
    });
    match r {
        Some(Ok(p)) => env.byte_array_from_slice(&p.to_bytes()).map(|a| a.into_raw()).unwrap_or(std::ptr::null_mut()),
        Some(Err(e)) => {
            throw(&mut env, &e);
            std::ptr::null_mut()
        }
        None => std::ptr::null_mut(),
    }
}

/// Записать документ с правкой в fd. Возвращает обратную правку (для отмены).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_editWrite<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    patch: jni::objects::JByteArray<'l>,
    fd: jint,
    listener: JObject<'l>,
) -> jni::sys::jbyteArray {
    use std::io::Write;
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return std::ptr::null_mut() };
    let bytes = env.convert_byte_array(&patch).unwrap_or_default();
    let Some(p) = jview_core::edit::Patch::from_bytes(&bytes) else {
        throw(&mut env, "bad patch");
        return std::ptr::null_mut();
    };
    let mut w = std::io::BufWriter::with_capacity(4 << 20, file);
    let r = jview_core::edit::write(&s.doc, &p, &mut w, &mut |d, t| call_progress(&mut env, &listener, 9, d, t)).and_then(|inv| {
        w.flush()?;
        Ok(inv)
    });
    match r {
        Ok(Some(inv)) => env.byte_array_from_slice(&inv.to_bytes()).map(|a| a.into_raw()).unwrap_or(std::ptr::null_mut()),
        Ok(None) => {
            throw(&mut env, "cancelled");
            std::ptr::null_mut()
        }
        Err(e) => {
            throw(&mut env, &e.to_string());
            std::ptr::null_mut()
        }
    }
}

/// Поиск с заменой: документ с заменами пишется в fd (отсоединённый, закрываем мы).
/// flags и scope — как у search. Возвращает число замен; -1 — отменено. Ошибка — исключение.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_replaceAll<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    h: jlong,
    pattern: JString<'l>,
    flags: jint,
    scope: jint,
    replacement: JString<'l>,
    fd: jint,
    listener: JObject<'l>,
) -> jlong {
    use std::io::Write;
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let Some(s) = session(h) else { return -1 };
    let o = jview_core::replace::ReplaceOptions {
        find: SearchOptions {
            pattern: jstr(&mut env, &pattern).unwrap_or_default(),
            regex: flags & 1 != 0,
            case_sensitive: flags & 2 != 0,
            whole_word: flags & 4 != 0,
            scope: match scope {
                1 => Scope::Keys,
                2 => Scope::Values,
                3 => Scope::Query,
                _ => Scope::All,
            },
            max_results: usize::MAX,
        },
        replacement: jstr(&mut env, &replacement).unwrap_or_default(),
    };
    if let Err(e) = jview_core::replace::check(&o) {
        throw(&mut env, &e);
        return -1;
    }
    let mut w = std::io::BufWriter::with_capacity(4 << 20, file);
    let r = jview_core::replace::replace_all(&s.doc.view(), s.doc.head(), &o, &mut w, &mut |d, t| call_progress(&mut env, &listener, 10, d, t))
        .and_then(|n| {
            w.flush()?;
            Ok(n)
        });
    match r {
        Ok(Some(n)) => n as jlong,
        Ok(None) => -1,
        Err(e) => {
            throw(&mut env, &e.to_string());
            -1
        }
    }
}

/// Имя файла для загруженного по адресу (см. jview_core::fetch::file_name_for_url).
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_fileNameForUrl<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    url: JString<'l>,
    content_type: JString<'l>,
    head: jni::objects::JByteArray<'l>,
) -> jstring {
    let url = jstr(&mut env, &url).unwrap_or_default();
    let ct = if content_type.is_null() { None } else { jstr(&mut env, &content_type) };
    let head = if head.is_null() { Vec::new() } else { env.convert_byte_array(&head).unwrap_or_default() };
    let n = jview_core::fetch::file_name_for_url(&url, ct.as_deref(), &head);
    ret_str(&mut env, &n)
}

/// Расширение по содержимому текста: ".json", ".xml", ".yaml", ".html".
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_jview_app_Native_extForContent<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, text: JString<'l>) -> jstring {
    let t = jstr(&mut env, &text).unwrap_or_default();
    let head: String = t.chars().take(2048).collect();
    let e = jview_core::fetch::ext_for_content(head.as_bytes());
    ret_str(&mut env, e)
}
