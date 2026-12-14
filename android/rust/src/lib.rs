//! JNI-мост: функции для класса `com.jview.app.Native`.
//!
//! Документ хранится в таблице сессий; Kotlin получает числовой номер.
//! Узел дерева передаётся как LongArray:
//!   значение: [0, index, keyStart, keyEnd, valStart, valEnd, kind, inArray] (keyStart = -1, если ключа нет)
//!   диапазон: [1, containerStart (-1 — корень документа), from, to]
#![cfg(unix)]

use jni::JNIEnv;
use jni::objects::{JClass, JLongArray, JObject, JString, JValue};
use jni::sys::{jint, jlong, jlongArray, jstring};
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
    listener: JObject<'l>,
) -> jlong {
    let name = jstr(&mut env, &name).unwrap_or_default();
    let temp = jstr(&mut env, &temp_dir);
    let enc = jstr(&mut env, &encoding).filter(|s| !s.is_empty());
    // SAFETY: Kotlin передаёт отсоединённый дескриптор (detachFd), закрываем его мы.
    let file = unsafe { File::from_raw_fd(fd) };
    let opts = OpenOptions { encoding: enc, temp_dir: temp.map(Into::into) };
    let r = Document::open_file(file, Path::new(&name), &opts, &mut |ph, d, t| {
        let code = match ph {
            Phase::Detecting => 0,
            Phase::Decoding => 1,
            Phase::Indexing => 2,
        };
        call_progress(&mut env, &listener, code, d, t)
    });
    match r {
        Ok(doc) => {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            SESSIONS.lock().unwrap().insert(id, Arc::new(Session { doc, hits: Mutex::new(Vec::new()), diff: Mutex::new(None) }));
            id
        }
        Err(e) => {
            throw(&mut env, &e.to_string());
            0
        }
    }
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
    let opts = OpenOptions { encoding: None, temp_dir: temp.map(Into::into) };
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
    out.push_str(&format!(
        ",\"size\":{},\"count\":{},\"multi\":{},\"format\":\"{}\",",
        d.file_size,
        d.index.root.child_count,
        d.is_multi_root(),
        if d.index.xml { "XML" } else { "JSON" }
    ));
    match &d.index.error {
        Some(e) => {
            out.push_str("\"error\":");
            json_str(&mut out, &e.message);
            out.push_str(&format!(",\"errorOffset\":{}}}", e.offset));
        }
        None => out.push_str("\"error\":null,\"errorOffset\":-1}"),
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
pub extern "system" fn Java_com_jview_app_Native_value<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, h: jlong, node: JLongArray<'l>, max_bytes: jint) -> jstring {
    let t = with_node(&mut env, h, &node, |v, n| outline::value_text(v, n, max_bytes.max(1024) as usize)).unwrap_or_default();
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
/// scope: 0 — везде, 1 — ключи, 2 — значения.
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
            _ => Scope::All,
        },
        max_results: max_results.max(1) as usize,
    };
    if let Err(e) = search::build_regex(&opts) {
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
