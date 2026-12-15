//! Редактирование: правка значения, переименование ключа, удаление узла.
//!
//! Файл не загружается в память: правка — это набор замен диапазонов байтов
//! (`Patch`). `write` копирует документ с заменами в новый файл и возвращает
//! обратную правку (для «Отменить»). Окно потом подменяет исходный файл
//! новым и открывает его заново.
//!
//! Править можно только несжатые файлы в UTF-8 (смещения в индексе совпадают
//! с байтами файла); остальные можно сохранить в UTF-8 и править копию.

use crate::export::{export_node, ExportMode};
use crate::node::{Child, ValueKind, View};
use crate::outline::{self, Node};
use crate::{tr, Document};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Больше этого значение в окне правки не показываем (его можно удалить или заменить целиком).
pub const EDIT_MAX: u64 = 1 << 20;

/// Замена байтов [start, end) на `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub start: u64,
    pub end: u64,
    pub text: Vec<u8>,
}

/// Одна правка: несколько непересекающихся замен (по возрастанию start).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Patch {
    pub parts: Vec<Part>,
}

impl Patch {
    fn one(start: u64, end: u64, text: impl Into<Vec<u8>>) -> Patch {
        Patch { parts: vec![Part { start, end, text: text.into() }] }
    }

    /// Смещение, где после правки стоит изменённый узел (чтобы выделить его снова).
    pub fn anchor(&self) -> u64 {
        self.parts.first().map_or(0, |p| p.start)
    }

    /// Сколько байт займёт отмена (удалённое/заменённое сохраняется в памяти).
    pub fn undo_size(&self) -> u64 {
        self.parts.iter().map(|p| p.end - p.start).sum()
    }

    /// Двоичная форма (для передачи между Kotlin и Rust).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for p in &self.parts {
            out.extend_from_slice(&p.start.to_le_bytes());
            out.extend_from_slice(&p.end.to_le_bytes());
            out.extend_from_slice(&(p.text.len() as u64).to_le_bytes());
            out.extend_from_slice(&p.text);
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Option<Patch> {
        let mut parts = Vec::new();
        let mut i = 0;
        let rd = |i: usize| -> Option<u64> { Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?)) };
        while i < b.len() {
            let start = rd(i)?;
            let end = rd(i + 8)?;
            let n = rd(i + 16)? as usize;
            let text = b.get(i + 24..i + 24 + n)?.to_vec();
            i += 24 + n;
            if end < start {
                return None;
            }
            parts.push(Part { start, end, text });
        }
        Some(Patch { parts })
    }
}

/// Можно ли править этот документ.
pub fn check_document(doc: &Document) -> Result<(), String> {
    if let Some(s) = doc.source {
        let f = s.name();
        return Err(tr!(
            "Файл {f} показано як JSON, тож правити його тут не можна. Збережіть його як JSON (Ctrl+S) і відкрийте копію.",
            "Файл {f} показан как JSON, поэтому править его здесь нельзя. Сохраните его как JSON (Ctrl+S) и откройте копию.",
            "The {f} file is shown as JSON, so it can't be edited here. Save it as JSON (Ctrl+S) and open the copy."
        ));
    }
    if !doc.repairs.is_empty() {
        return Err(tr!(
            "У файлі були помилки, тож показано виправлену копію — правити її тут не можна. Збережіть її (Ctrl+S) і відкрийте.",
            "В файле были ошибки, поэтому показана исправленная копия — править её здесь нельзя. Сохраните её (Ctrl+S) и откройте.",
            "The file had errors, so a repaired copy is shown — it can't be edited here. Save it (Ctrl+S) and open it."
        ));
    }
    if doc.packed.is_some() {
        return Err(tr!(
            "Архів не можна правити. Збережіть файл (Ctrl+S) і відкрийте копію.",
            "Архив нельзя править. Сохраните файл (Ctrl+S) и откройте копию.",
            "Archives can't be edited. Save the file (Ctrl+S) and open the copy."
        ));
    }
    if doc.encoding.encoding.needs_transcode() {
        let enc = doc.encoding.encoding.name();
        return Err(tr!(
            "Правити можна лише файли в UTF-8, а цей у {enc}. Збережіть його (Ctrl+S, буде UTF-8) і відкрийте копію.",
            "Править можно только файлы в UTF-8, а этот в {enc}. Сохраните его (Ctrl+S, будет UTF-8) и откройте копию.",
            "Only UTF-8 files can be edited, and this one is {enc}. Save it (Ctrl+S, it becomes UTF-8) and open the copy."
        ));
    }
    if doc.index.error.is_some() {
        return Err(tr!(
            "У файлі є помилка, тож правити його небезпечно. Спершу виправте її в іншому редакторі.",
            "В файле есть ошибка, поэтому править его небезопасно. Сначала исправьте её в другом редакторе.",
            "The file has an error, so editing it is unsafe. Fix it in another editor first."
        ));
    }
    Ok(())
}

/// Что показать в поле правки.
#[derive(Clone, Debug)]
pub struct Editable {
    /// Текущее значение: для строк и текста — сам текст, для остального — JSON/XML как есть.
    pub text: String,
    /// true — поле содержит JSON/XML-разметку (а не просто текст).
    pub raw: bool,
    /// Ключ или имя, если его можно переименовать.
    pub name: Option<String>,
    pub can_delete: bool,
    /// Значение слишком большое для поля правки (текст — пояснение).
    pub too_large: Option<String>,
}

fn too_big() -> String {
    tr!(
        "Значення завелике для правки (більше 1 МБ). Його можна видалити або замінити.",
        "Значение слишком большое для правки (больше 1 МБ). Его можно удалить или заменить.",
        "The value is too large to edit (over 1 MB). It can be deleted or replaced."
    )
}

fn not_editable() -> String {
    tr!(
        "Виберіть значення: діапазон [0 … 999] правити не можна.",
        "Выберите значение: диапазон [0 … 999] править нельзя.",
        "Select a value: a range like [0 … 999] can't be edited."
    )
}

fn value_child(n: &Node) -> Result<&Child, String> {
    match n {
        Node::Value { child, .. } => Ok(child),
        Node::Group { .. } => Err(not_editable()),
    }
}

/// Узел верхнего уровня (корень документа или строка NDJSON)?
fn top_level(v: &View, ch: &Child) -> bool {
    outline::reveal_positions(v, ch.key.map_or(ch.value.start, |k| k.start)).len() <= 1
}

/// Начать правку узла: текущий текст и что с узлом можно делать.
pub fn begin(v: &View, n: &Node) -> Result<Editable, String> {
    let ch = value_child(n)?;
    let top = top_level(v, ch);
    let multi = v.root().child_count > 1;
    let name = if v.idx.xml {
        match ch.kind {
            ValueKind::Element | ValueKind::Attribute => Some(crate::xml::name_text(v, ch)),
            _ => None,
        }
    } else {
        ch.key.map(|k| v.string_value(k, 10_000).0)
    };
    let can_delete = !top || (multi && !v.idx.xml);
    if ch.value.len() > EDIT_MAX {
        return Ok(Editable { text: String::new(), raw: true, name, can_delete, too_large: Some(too_big()) });
    }
    let (text, raw) = match ch.kind {
        ValueKind::String => (v.string_value(ch.value, usize::MAX).0, false),
        ValueKind::Object | ValueKind::Array => {
            let mut buf = Vec::new();
            let mode = if top && multi { ExportMode::Minify } else { ExportMode::Pretty };
            let _ = export_node(v, n, mode, &mut buf, &mut |_, _| true);
            (String::from_utf8_lossy(&buf).trim_end().to_string(), true)
        }
        ValueKind::Attribute | ValueKind::Text | ValueKind::CData | ValueKind::Comment => (crate::xml::node_text(v, ch, usize::MAX).0, false),
        _ => (String::from_utf8_lossy(v.raw(ch.value)).into_owned(), true),
    };
    Ok(Editable { text, raw, name, can_delete, too_large: None })
}

pub(crate) fn xml_escape(s: &str, quote: Option<u8>) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' if quote.is_none() => out.push_str("&gt;"),
            '"' if quote == Some(b'"') => out.push_str("&quot;"),
            '\'' if quote == Some(b'\'') => out.push_str("&apos;"),
            '\n' if quote.is_some() => out.push_str("&#10;"),
            '\r' if quote.is_some() => out.push_str("&#13;"),
            '\t' if quote.is_some() => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
    out
}

fn invalid_json(e: impl std::fmt::Display) -> String {
    tr!("Це не JSON: {e}", "Это не JSON: {e}", "Not valid JSON: {e}")
}

/// Новое значение узла. `raw` — `text` это JSON/XML-разметка (иначе обычный текст).
pub fn set_value(v: &View, n: &Node, text: &str, raw: bool) -> Result<Patch, String> {
    let ch = value_child(n)?;
    let span = ch.value;
    if v.idx.xml {
        let new = match ch.kind {
            ValueKind::Attribute => {
                let q = v.raw(span).first().copied().filter(|b| matches!(b, b'"' | b'\'')).unwrap_or(b'"');
                let qc = q as char;
                format!("{qc}{}{qc}", xml_escape(text, Some(q)))
            }
            ValueKind::Text => xml_escape(text, None),
            ValueKind::CData => {
                if text.contains("]]>") {
                    return Err(tr!("У CDATA не може бути «]]>»", "В CDATA не может быть «]]>»", "CDATA can't contain “]]>”"));
                }
                format!("<![CDATA[{text}]]>")
            }
            ValueKind::Comment => {
                if text.contains("--") {
                    return Err(tr!("У коментарі не може бути «--»", "В комментарии не может быть «--»", "A comment can't contain “--”"));
                }
                format!("<!--{text}-->")
            }
            _ => {
                // элемент или инструкция — разметка целиком, проверяем, что она правильная
                let t = text.trim();
                let idx = crate::build_index(t.as_bytes(), &mut |_, _| true).map_err(|_| String::new())?;
                if !idx.xml || t.is_empty() {
                    return Err(tr!("Це не XML", "Это не XML", "Not valid XML"));
                }
                if let Some(e) = idx.error {
                    let m = e.message;
                    return Err(tr!("Помилка XML: {m}", "Ошибка XML: {m}", "XML error: {m}"));
                }
                t.to_string()
            }
        };
        return Ok(Patch::one(span.start, span.end, new));
    }
    let new = if !raw && ch.kind == ValueKind::String {
        serde_json::to_string(text).unwrap()
    } else {
        let t = text.trim();
        let val: serde_json::Value = serde_json::from_str(t).map_err(invalid_json)?;
        // строка NDJSON должна остаться одной строкой
        if top_level(v, ch) && v.root().child_count > 1 && t.contains('\n') {
            serde_json::to_string(&val).unwrap()
        } else {
            t.to_string()
        }
    };
    Ok(Patch::one(span.start, span.end, new))
}

fn xml_name_ok(s: &str) -> bool {
    let mut it = s.chars();
    match it.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    it.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

/// Переименовать ключ (JSON), элемент или атрибут (XML).
pub fn rename(v: &View, n: &Node, name: &str) -> Result<Patch, String> {
    let ch = value_child(n)?;
    if v.idx.xml {
        if !xml_name_ok(name) {
            return Err(tr!("Неправильне ім’я XML: «{name}»", "Неправильное имя XML: «{name}»", "Invalid XML name: “{name}”"));
        }
        match ch.kind {
            ValueKind::Attribute => {
                let k = ch.key.ok_or_else(not_editable)?;
                Ok(Patch::one(k.start, k.end, name))
            }
            ValueKind::Element => {
                // имя в открывающем теге: сразу после '<'
                let raw = v.raw(ch.value);
                let s = ch.value.start + 1;
                let nlen = raw[1..].iter().take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'>' | b'/')).count() as u64;
                let mut parts = vec![Part { start: s, end: s + nlen, text: name.as_bytes().to_vec() }];
                // закрывающий тег </имя>, если элемент не самозакрывающийся
                if !raw.ends_with(b"/>") {
                    if let Some(p) = raw.windows(2).rposition(|w| w == b"</") {
                        let es = ch.value.start + p as u64 + 2;
                        let elen = raw[p + 2..].iter().take_while(|b| !b.is_ascii_whitespace() && **b != b'>').count() as u64;
                        parts.push(Part { start: es, end: es + elen, text: name.as_bytes().to_vec() });
                    }
                }
                Ok(Patch { parts })
            }
            _ => Err(tr!("Тут немає імені", "Здесь нет имени", "This has no name")),
        }
    } else {
        let k = ch.key.ok_or_else(|| tr!("Перейменувати можна лише ключ в об’єкті", "Переименовать можно только ключ в объекте", "Only an object key can be renamed"))?;
        Ok(Patch::one(k.start, k.end, serde_json::to_string(name).unwrap()))
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Удалить узел (вместе с запятой, если это элемент массива или объекта JSON).
pub fn delete(v: &View, n: &Node) -> Result<Patch, String> {
    let ch = value_child(n)?;
    let d = v.data;
    let top = top_level(v, ch);
    if top && (v.idx.xml || v.root().child_count <= 1) {
        return Err(tr!("Корінь документа видалити не можна", "Корень документа удалить нельзя", "The document root can't be deleted"));
    }
    let start = if v.idx.xml && ch.kind != ValueKind::Attribute { ch.value.start } else { ch.key.map_or(ch.value.start, |k| k.start) } as usize;
    let end = ch.value.end as usize;
    if v.idx.xml {
        let mut s = start;
        if ch.kind == ValueKind::Attribute {
            while s > 0 && is_ws(d[s - 1]) {
                s -= 1;
            }
        } else {
            // элемент на своей строке — убрать и отступ перед ним
            let mut t = s;
            while t > 0 && matches!(d[t - 1], b' ' | b'\t') {
                t -= 1;
            }
            if t > 0 && d[t - 1] == b'\n' {
                s = t - 1;
            }
        }
        return Ok(Patch::one(s as u64, end as u64, Vec::new()));
    }
    if top {
        // строка NDJSON — целиком, с переводом строки
        let mut e = end;
        while e < d.len() && matches!(d[e], b' ' | b'\t' | b'\r') {
            e += 1;
        }
        if e < d.len() && d[e] == b'\n' {
            e += 1;
        }
        return Ok(Patch::one(start as u64, e as u64, Vec::new()));
    }
    // после значения запятая? — удаляем её и пробелы до следующего
    let mut e = end;
    while e < d.len() && is_ws(d[e]) {
        e += 1;
    }
    if e < d.len() && d[e] == b',' {
        e += 1;
        while e < d.len() && is_ws(d[e]) {
            e += 1;
        }
        return Ok(Patch::one(start as u64, e as u64, Vec::new()));
    }
    // последний элемент: запятая перед ним
    let mut s = start;
    while s > 0 && is_ws(d[s - 1]) {
        s -= 1;
    }
    if s > 0 && d[s - 1] == b',' {
        return Ok(Patch::one(s as u64 - 1, end as u64, Vec::new()));
    }
    // единственный элемент
    Ok(Patch::one(start as u64, end as u64, Vec::new()))
}

fn check_parts(doc: &Document, p: &Patch) -> Result<(), String> {
    let len = doc.data().len() as u64;
    let mut prev = 0;
    for part in &p.parts {
        if part.start < prev || part.end < part.start || part.end > len {
            return Err("bad patch".into());
        }
        prev = part.end;
    }
    Ok(())
}

/// Записать документ с правкой в `out`. Возвращает обратную правку; None — отменено.
pub fn write(doc: &Document, p: &Patch, out: &mut dyn Write, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::io::Result<Option<Patch>> {
    check_parts(doc, p).map_err(std::io::Error::other)?;
    let data = doc.data();
    let total = data.len() as u64;
    out.write_all(doc.head())?;
    let mut pos = 0usize;
    let mut inverse = Vec::new();
    let mut shift: i64 = 0;
    let mut copy = |out: &mut dyn Write, from: usize, to: usize| -> std::io::Result<bool> {
        let mut i = from;
        while i < to {
            let j = (i + (8 << 20)).min(to);
            out.write_all(&data[i..j])?;
            i = j;
            if !progress(i as u64, total) {
                return Ok(false);
            }
        }
        Ok(true)
    };
    for part in &p.parts {
        if !copy(out, pos, part.start as usize)? {
            return Ok(None);
        }
        out.write_all(&part.text)?;
        let new_start = (part.start as i64 + shift) as u64;
        inverse.push(Part { start: new_start, end: new_start + part.text.len() as u64, text: data[part.start as usize..part.end as usize].to_vec() });
        shift += part.text.len() as i64 - (part.end - part.start) as i64;
        pos = part.end as usize;
    }
    if !copy(out, pos, data.len())? {
        return Ok(None);
    }
    out.flush()?;
    progress(total, total);
    Ok(Some(Patch { parts: inverse }))
}

/// Временный файл рядом с `path` (в той же папке, чтобы потом заменить его быстро).
pub fn temp_path(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let dir = path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    dir.join(format!(".{name}.jview-edit"))
}

/// Записать правку во временный файл рядом с исходным. Затем, когда документ
/// закрыт (файл не отображён в память), вызвать `commit`.
pub fn write_temp(doc: &Document, p: &Patch, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<(PathBuf, Patch)>, String> {
    let tmp = temp_path(&doc.path);
    let r = (|| -> std::io::Result<Option<Patch>> {
        let f = std::fs::File::create(&tmp)?;
        let mut w = std::io::BufWriter::with_capacity(4 << 20, f);
        let inv = write(doc, p, &mut w, progress)?;
        w.flush()?;
        w.get_ref().sync_all()?;
        Ok(inv)
    })();
    match r {
        Ok(Some(inv)) => Ok(Some((tmp, inv))),
        Ok(None) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(None)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e.to_string())
        }
    }
}

/// Подменить исходный файл временным (документ к этому моменту должен быть закрыт).
pub fn commit(tmp: &Path, path: &Path) -> Result<(), String> {
    match std::fs::rename(tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // другой том или файл занят на переименование — копируем содержимое
            let r = std::fs::copy(tmp, path).map(|_| ()).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(tmp);
            r
        }
    }
}
