//! Исправление ошибок в JSON и показ места ошибки.
//!
//! Если файл JSON не разбирается, при открытии пробуем исправить частые
//! ошибки: пропущенные и лишние запятые, незакрытые скобки и кавычки в
//! обрезанном файле, комментарии, одинарные кавычки, ключи без кавычек,
//! `NaN` / `undefined` / `True`, лишние символы и перепутанные скобки.
//! Исходный файл не меняется: исправленный текст пишется во временный файл,
//! а список исправлений (строка, позиция, что сделано) показывается пользователю.
//!
//! Если исправить не удалось — [`context`] показывает место ошибки: строку,
//! позицию и несколько строк вокруг с отметкой `^`.

use crate::tr;

/// Одно исправление.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    /// Место в исходном файле (байты от начала текста).
    pub offset: u64,
    /// Строка и позиция (символ) в исходном файле, с 1.
    pub line: u64,
    pub col: u64,
    /// Место в исправленном тексте (для перехода в дереве).
    pub at: u64,
    /// Что было не так и что сделано.
    pub what: String,
}

impl Fix {
    pub fn describe(&self) -> String {
        let (l, c, w) = (self.line, self.col, &self.what);
        tr!("рядок {l}, позиція {c}: {w}", "строка {l}, позиция {c}: {w}", "line {l}, column {c}: {w}")
    }
}

/// Больше исправлений не делаем: файл, скорее всего, вовсе не JSON.
const MAX_FIXES: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    /// Объект: ждём ключ или `}` (после `{`).
    KeyOrEnd,
    /// Объект: ждём ключ (после запятой).
    Key,
    Colon,
    /// Значение в объекте.
    Value,
    /// После значения в объекте: `,` или `}`.
    ObjNext,
    /// Массив: ждём значение или `]` (после `[`).
    ItemOrEnd,
    /// Массив: ждём значение (после запятой).
    Item,
    /// После значения в массиве: `,` или `]`.
    ArrNext,
}

struct Fixer<'a> {
    d: &'a [u8],
    i: usize,
    out: Vec<u8>,
    /// Открытые контейнеры: (объект?, состояние).
    stack: Vec<(bool, St)>,
    fixes: Vec<(u64, u64, String)>,
    /// Где в `out` стоит последняя запятая (для удаления лишней).
    last_comma: Option<usize>,
    /// На верхнем уровне уже было значение.
    top_value: bool,
    /// Последнее значение массива — строка: (где запятая перед ней, где строка) в `out`.
    item_str: Option<(Option<usize>, usize)>,
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'-' | b'+' | b'.') || b >= 0x80
}

impl<'a> Fixer<'a> {
    fn fix(&mut self, offset: usize, what: String) -> bool {
        self.fixes.push((offset as u64, self.out.len() as u64, what));
        self.fixes.len() <= MAX_FIXES
    }

    fn state(&self) -> Option<St> {
        self.stack.last().map(|f| f.1)
    }

    fn set(&mut self, s: St) {
        if let Some(f) = self.stack.last_mut() {
            f.1 = s;
        }
    }

    /// Перед значением (или ключом): вставить пропущенное, если нужно.
    /// false — значение здесь не к месту (выбросить).
    fn before_value(&mut self, at: usize, is_key_like: bool) -> bool {
        match self.state() {
            None => {
                self.top_value = true;
                true
            }
            Some(St::ObjNext) => {
                self.out.push(b',');
                self.fix(at, tr!("пропущено кому — додано", "пропущена запятая — добавлена", "missing comma — added"));
                self.set(St::Key);
                self.before_value(at, is_key_like)
            }
            Some(St::ArrNext) => {
                self.last_comma = Some(self.out.len());
                self.out.push(b',');
                self.fix(at, tr!("пропущено кому — додано", "пропущена запятая — добавлена", "missing comma — added"));
                self.set(St::Item);
                true
            }
            Some(St::Colon) => {
                self.out.push(b':');
                self.fix(at, tr!("пропущено двокрапку після ключа — додано", "пропущено двоеточие после ключа — добавлено", "missing colon after the key — added"));
                self.set(St::Value);
                true
            }
            Some(St::KeyOrEnd) | Some(St::Key) => {
                if !is_key_like {
                    // значение без ключа: `{1, 2}` → подставить ключ
                    self.out.extend_from_slice(b"\"\":");
                    self.fix(at, tr!("значення без ключа — додано порожній ключ", "значение без ключа — добавлен пустой ключ", "value without a key — added an empty key"));
                    self.set(St::Value);
                }
                true
            }
            Some(_) => true,
        }
    }

    /// После значения.
    fn after_value(&mut self) {
        match self.state() {
            Some(St::Value) => self.set(St::ObjNext),
            Some(St::ItemOrEnd) | Some(St::Item) => self.set(St::ArrNext),
            _ => {}
        }
    }

    /// После строки: ключ или значение.
    fn after_string(&mut self) {
        match self.state() {
            Some(St::KeyOrEnd) | Some(St::Key) => self.set(St::Colon),
            _ => self.after_value(),
        }
    }

    /// Закрыть верхний контейнер (с учётом незаконченного состояния).
    fn close_top(&mut self, at: usize, explicit: bool) {
        let Some((obj, st)) = self.stack.last().copied() else { return };
        match st {
            St::Colon => {
                self.out.extend_from_slice(b":null");
                self.fix(at, tr!("ключ без значення — додано null", "ключ без значения — добавлен null", "key without a value — added null"));
            }
            St::Value => {
                self.out.extend_from_slice(b"null");
                self.fix(at, tr!("пропущено значення — додано null", "пропущено значение — добавлен null", "missing value — added null"));
            }
            St::Key | St::Item => {
                // запятая перед закрывающей скобкой
                if let Some(p) = self.last_comma.take() {
                    self.out.remove(p);
                    for f in self.fixes.iter_mut() {
                        if f.1 > p as u64 {
                            f.1 -= 1;
                        }
                    }
                    self.fix(at, tr!("зайва кома перед дужкою — прибрано", "лишняя запятая перед скобкой — убрана", "extra comma before the bracket — removed"));
                }
            }
            _ => {}
        }
        self.out.push(if obj { b'}' } else { b']' });
        if !explicit {
            let c = if obj { '}' } else { ']' };
            self.fix(at, tr!("не закрито дужку — додано {c}", "не закрыта скобка — добавлена {c}", "unclosed bracket — added {c}"));
        }
        self.stack.pop();
        self.after_value();
    }

    /// Строка в кавычках `q`; для одинарных — переводится в двойные.
    fn string(&mut self, q: u8) -> bool {
        let d = self.d;
        let start = self.i;
        if q != b'"' && !self.fix(start, tr!("рядок в одинарних лапках — замінено на подвійні", "строка в одинарных кавычках — заменена на двойные", "single-quoted string — changed to double quotes")) {
            return false;
        }
        self.out.push(b'"');
        let mut i = start + 1;
        let mut bad_ctrl = false;
        loop {
            if i >= d.len() {
                self.out.push(b'"');
                if !self.fix(d.len(), tr!("не закрито лапки в кінці файлу — додано \"", "не закрыты кавычки в конце файла — добавлена \"", "unclosed quote at the end of the file — added \"")) {
                    return false;
                }
                break;
            }
            let c = d[i];
            if c == q {
                self.out.push(b'"');
                i += 1;
                break;
            }
            match c {
                b'\\' => {
                    let e = d.get(i + 1).copied();
                    match e {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.out.extend_from_slice(&d[i..i + 2]);
                            i += 2;
                        }
                        Some(b'u') if d.len() >= i + 6 && d[i + 2..i + 6].iter().all(|b| b.is_ascii_hexdigit()) => {
                            self.out.extend_from_slice(&d[i..i + 6]);
                            i += 6;
                        }
                        Some(b'\'') if q == b'\'' => {
                            self.out.push(b'\'');
                            i += 2;
                        }
                        _ => {
                            // неверная последовательность: обратная косая черта как символ
                            self.out.extend_from_slice(b"\\\\");
                            if !self.fix(i, tr!("неправильна послідовність \\ у рядку — екрановано", "неверная последовательность \\ в строке — экранирована", "invalid \\ escape in a string — escaped")) {
                                return false;
                            }
                            i += 1;
                        }
                    }
                }
                b'"' => {
                    // двойная кавычка внутри одинарных
                    self.out.extend_from_slice(b"\\\"");
                    i += 1;
                }
                0..=0x1f => {
                    let esc = match c {
                        b'\n' => "\\n".to_string(),
                        b'\r' => "\\r".to_string(),
                        b'\t' => "\\t".to_string(),
                        _ => format!("\\u{c:04x}"),
                    };
                    self.out.extend_from_slice(esc.as_bytes());
                    if !bad_ctrl {
                        bad_ctrl = true;
                        if !self.fix(i, tr!("перенесення рядка або керівний символ усередині рядка — екрановано", "перенос строки или управляющий символ внутри строки — экранирован", "line break or control character inside a string — escaped")) {
                            return false;
                        }
                    }
                    i += 1;
                }
                _ => {
                    self.out.push(c);
                    i += 1;
                }
            }
        }
        self.i = i;
        true
    }

    /// Слово: число, true/false/null, ключ без кавычек и т. п.
    fn word(&mut self) -> bool {
        let d = self.d;
        let s = self.i;
        let mut e = s;
        while e < d.len() && is_word(d[e]) {
            e += 1;
        }
        // "-Infinity" и т. п. — целиком; знак отдельно — тоже слово
        let w = String::from_utf8_lossy(&d[s..e]).into_owned();
        self.i = e;
        let key_pos = matches!(self.state(), Some(St::KeyOrEnd) | Some(St::Key));
        if key_pos {
            let mut b = Vec::new();
            b.push(b'"');
            for ch in w.chars() {
                if ch == '"' || ch == '\\' {
                    b.push(b'\\');
                }
                let mut buf = [0u8; 4];
                b.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            b.push(b'"');
            self.out.extend_from_slice(&b);
            self.set(St::Colon);
            return self.fix(s, tr!("ключ без лапок — додано лапки", "ключ без кавычек — добавлены кавычки", "key without quotes — added quotes"));
        }
        // число по правилам JSON?
        if is_json_number(w.as_bytes()) || matches!(w.as_str(), "true" | "false" | "null") {
            if !self.before_value(s, false) {
                return false;
            }
            self.out.extend_from_slice(w.as_bytes());
            self.after_value();
            return true;
        }
        let (repl, what): (String, String) = match w.as_str() {
            "True" | "TRUE" => ("true".into(), tr!("{w} замінено на true", "{w} заменено на true", "{w} replaced with true")),
            "False" | "FALSE" => ("false".into(), tr!("{w} замінено на false", "{w} заменено на false", "{w} replaced with false")),
            "None" | "NULL" | "Null" | "nil" | "undefined" | "NaN" | "Infinity" | "-Infinity" | "+Infinity" => {
                ("null".into(), tr!("{w} не буває в JSON — замінено на null", "{w} не бывает в JSON — заменено на null", "{w} is not valid JSON — replaced with null"))
            }
            _ => match fix_number(&w) {
                Some(n) => (n.clone(), tr!("неправильне число {w} — записано як {n}", "неправильное число {w} — записано как {n}", "invalid number {w} — written as {n}")),
                None => {
                    if self.state().is_none() {
                        // текст вне JSON (например, имя функции JSONP) — выбросить
                        return self.fix(s, tr!("зайвий текст «{w}» поза даними — прибрано", "лишний текст «{w}» вне данных — убран", "extra text “{w}” outside the data — removed"));
                    }
                    let q = serde_json::to_string(&w).unwrap_or_default();
                    (q, tr!("значення без лапок {w} — додано лапки", "значение без кавычек {w} — добавлены кавычки", "value without quotes {w} — added quotes"))
                }
            },
        };
        if !self.before_value(s, false) {
            return false;
        }
        self.out.extend_from_slice(repl.as_bytes());
        self.after_value();
        self.fix(s, what)
    }

    fn run(&mut self, progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<bool> {
        let d = self.d;
        let mut tick = 0u32;
        while self.i < d.len() {
            tick += 1;
            if tick % 65536 == 0 && !progress(self.i as u64, d.len() as u64) {
                return None;
            }
            let at = self.i;
            let c = d[at];
            match c {
                b' ' | b'\t' | b'\n' | b'\r' => {
                    self.out.push(c);
                    self.i += 1;
                }
                b'/' if d.get(at + 1) == Some(&b'/') => {
                    let e = memchr::memchr(b'\n', &d[at..]).map(|p| at + p).unwrap_or(d.len());
                    self.i = e;
                    if !self.fix(at, tr!("коментар — прибрано", "комментарий — убран", "comment — removed")) {
                        return Some(false);
                    }
                }
                b'/' if d.get(at + 1) == Some(&b'*') => {
                    let e = memchr::memmem::find(&d[at + 2..], b"*/").map(|p| at + 2 + p + 2).unwrap_or(d.len());
                    self.i = e;
                    if !self.fix(at, tr!("коментар — прибрано", "комментарий — убран", "comment — removed")) {
                        return Some(false);
                    }
                }
                b'"' | b'\'' => {
                    if !self.before_value(at, true) {
                        return Some(false);
                    }
                    let in_array = matches!(self.state(), Some(St::Item | St::ItemOrEnd));
                    let comma = self.last_comma;
                    let start = self.out.len();
                    if !self.string(c) {
                        return Some(false);
                    }
                    self.after_string();
                    if in_array {
                        self.item_str = Some((comma, start));
                        self.last_comma = None;
                        continue;
                    }
                }
                b'{' | b'[' => {
                    if !self.before_value(at, false) {
                        return Some(false);
                    }
                    self.out.push(c);
                    self.stack.push(if c == b'{' { (true, St::KeyOrEnd) } else { (false, St::ItemOrEnd) });
                    self.last_comma = None;
                    self.i += 1;
                }
                b'}' | b']' => {
                    let obj = c == b'}';
                    let b = c as char;
                    self.i += 1;
                    match self.stack.iter().rposition(|f| f.0 == obj) {
                        _ if self.stack.is_empty() => {
                            if !self.fix(at, tr!("зайва дужка {b} — прибрано", "лишняя скобка {b} — убрана", "extra bracket {b} — removed")) {
                                return Some(false);
                            }
                        }
                        Some(k) => {
                            // пропущенные закрывающие скобки внутри
                            while self.stack.len() > k + 1 {
                                self.close_top(at, false);
                            }
                            self.close_top(at, true);
                        }
                        None => {
                            let want = if self.stack.last().unwrap().0 { '}' } else { ']' };
                            if !self.fix(at, tr!("дужка {b} замість {want} — виправлено", "скобка {b} вместо {want} — исправлено", "bracket {b} instead of {want} — fixed")) {
                                return Some(false);
                            }
                            self.close_top(at, true);
                        }
                    }
                }
                b':' => {
                    self.i += 1;
                    // `"b": [1, 2, "c": …` — массив не закрыт, а "c" — следующий ключ объекта
                    let parent_obj = self.stack.len() >= 2 && self.stack[self.stack.len() - 2].0;
                    if let (Some(St::ArrNext), true, Some((comma, start))) = (self.state(), parent_obj, self.item_str) {
                        let key = self.out[start..].to_vec();
                        let cut = comma.unwrap_or(start);
                        // пробелы перед ключом оставить после новой скобки
                        let ws: Vec<u8> = self.out[cut..start].iter().copied().filter(|b| *b != b',').collect();
                        self.out.truncate(cut);
                        for f in self.fixes.iter_mut() {
                            f.1 = f.1.min(cut as u64);
                        }
                        self.out.push(b']');
                        self.stack.pop();
                        self.after_value();
                        self.out.push(b',');
                        self.out.extend_from_slice(&ws);
                        self.out.extend_from_slice(&key);
                        self.out.push(b':');
                        self.set(St::Value);
                        self.item_str = None;
                        if !self.fix(at, tr!("не закрито дужку ] перед ключем — додано", "не закрыта скобка ] перед ключом — добавлена", "unclosed ] before a key — added")) {
                            return Some(false);
                        }
                        continue;
                    }
                    match self.state() {
                        Some(St::Colon) => {
                            self.out.push(b':');
                            self.set(St::Value);
                        }
                        _ => {
                            if !self.fix(at, tr!("зайва двокрапка — прибрано", "лишнее двоеточие — убрано", "extra colon — removed")) {
                                return Some(false);
                            }
                        }
                    }
                }
                b',' => {
                    self.i += 1;
                    match self.state() {
                        Some(St::ObjNext) => {
                            self.last_comma = Some(self.out.len());
                            self.out.push(b',');
                            self.set(St::Key);
                        }
                        Some(St::ArrNext) => {
                            self.last_comma = Some(self.out.len());
                            self.out.push(b',');
                            self.set(St::Item);
                        }
                        Some(St::Value) => {
                            // `"a": ,` — значение пропущено
                            self.out.extend_from_slice(b"null,");
                            self.last_comma = Some(self.out.len() - 1);
                            self.set(St::Key);
                            if !self.fix(at, tr!("пропущено значення — додано null", "пропущено значение — добавлен null", "missing value — added null")) {
                                return Some(false);
                            }
                        }
                        Some(St::Colon) => {
                            self.out.extend_from_slice(b":null,");
                            self.last_comma = Some(self.out.len() - 1);
                            self.set(St::Key);
                            if !self.fix(at, tr!("ключ без значення — додано null", "ключ без значения — добавлен null", "key without a value — added null")) {
                                return Some(false);
                            }
                        }
                        _ => {
                            if !self.fix(at, tr!("зайва кома — прибрано", "лишняя запятая — убрана", "extra comma — removed")) {
                                return Some(false);
                            }
                        }
                    }
                }
                b'#' if matches!(self.state(), None | Some(St::KeyOrEnd | St::Key | St::ObjNext | St::ArrNext | St::ItemOrEnd)) => {
                    let e = memchr::memchr(b'\n', &d[at..]).map(|p| at + p).unwrap_or(d.len());
                    self.i = e;
                    if !self.fix(at, tr!("коментар — прибрано", "комментарий — убран", "comment — removed")) {
                        return Some(false);
                    }
                }
                _ if is_word(c) => {
                    if !self.word() {
                        return Some(false);
                    }
                }
                0xEF if d[at..].starts_with(b"\xEF\xBB\xBF") => {
                    self.i += 3;
                }
                _ => {
                    // посторонний символ: `(`, `)`, `;`, `=`…
                    let ch = std::str::from_utf8(&d[at..d.len().min(at + 4)]).ok().and_then(|s| s.chars().next()).unwrap_or(c as char);
                    self.i += ch.len_utf8().max(1);
                    if !self.fix(at, tr!("зайвий символ «{ch}» — прибрано", "лишний символ «{ch}» — убран", "extra character “{ch}” — removed")) {
                        return Some(false);
                    }
                }
            }
            if !matches!(c, b',' | b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'#') {
                self.last_comma = None;
                self.item_str = None;
            }
        }
        // конец файла: закрыть всё
        while !self.stack.is_empty() {
            self.close_top(d.len(), false);
        }
        self.out.push(b'\n');
        Some(true)
    }
}

fn is_json_number(w: &[u8]) -> bool {
    let mut i = 0;
    let n = w.len();
    if i < n && w[i] == b'-' {
        i += 1;
    }
    if i >= n {
        return false;
    }
    if w[i] == b'0' {
        i += 1;
    } else if w[i].is_ascii_digit() {
        while i < n && w[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if i < n && w[i] == b'.' {
        i += 1;
        let s = i;
        while i < n && w[i].is_ascii_digit() {
            i += 1;
        }
        if i == s {
            return false;
        }
    }
    if i < n && (w[i] == b'e' || w[i] == b'E') {
        i += 1;
        if i < n && (w[i] == b'+' || w[i] == b'-') {
            i += 1;
        }
        let s = i;
        while i < n && w[i].is_ascii_digit() {
            i += 1;
        }
        if i == s {
            return false;
        }
    }
    i == n
}

/// `+1`, `.5`, `5.`, `007`, `0x1F` → правильное число JSON.
fn fix_number(w: &str) -> Option<String> {
    let (neg, body) = match w.as_bytes().first()? {
        b'-' => (true, &w[1..]),
        b'+' => (false, &w[1..]),
        _ => (false, w),
    };
    let sign = if neg { "-" } else { "" };
    if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).ok().map(|v| format!("{sign}{v}"));
    }
    if !body.bytes().next()?.is_ascii_digit() && !body.starts_with('.') {
        return None;
    }
    let v: f64 = body.parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    // целое без лишних нулей впереди
    if body.bytes().all(|b| b.is_ascii_digit()) {
        let t = body.trim_start_matches('0');
        return Some(format!("{sign}{}", if t.is_empty() { "0" } else { t }));
    }
    let s = format!("{sign}{v}");
    is_json_number(s.as_bytes()).then_some(s)
}

/// Строка и позиция (символ, с 1) для смещения в тексте.
pub fn line_col(d: &[u8], offset: u64) -> (u64, u64) {
    let off = (offset as usize).min(d.len());
    let line = memchr::memchr_iter(b'\n', &d[..off]).count() as u64 + 1;
    let ls = memchr::memrchr(b'\n', &d[..off]).map(|p| p + 1).unwrap_or(0);
    let col = String::from_utf8_lossy(&d[ls..off]).chars().count() as u64 + 1;
    (line, col)
}

/// Исправить JSON. Ok(None) — исправить не удалось (или нечего);
/// Err — отменено через `progress`.
pub fn repair(d: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<(Vec<u8>, Vec<Fix>)>, crate::index::Cancelled> {
    let mut f = Fixer { d, i: 0, out: Vec::with_capacity(d.len() + d.len() / 64 + 16), stack: Vec::new(), fixes: Vec::new(), last_comma: None, top_value: false, item_str: None };
    match f.run(progress) {
        None => return Err(crate::index::Cancelled),
        Some(false) => return Ok(None),
        Some(true) => {}
    }
    if f.fixes.is_empty() {
        return Ok(None);
    }
    // проверка: исправленное должно разбираться без ошибок
    let idx = crate::index::build(&f.out, progress)?;
    if idx.error.is_some() || idx.xml || idx.root.child_count == 0 {
        return Ok(None);
    }
    // строки и позиции — одним проходом по возрастанию смещений
    let mut order: Vec<usize> = (0..f.fixes.len()).collect();
    order.sort_by_key(|&k| f.fixes[k].0);
    let mut fixes: Vec<Option<Fix>> = vec![None; f.fixes.len()];
    let (mut line, mut ls, mut pos) = (1u64, 0usize, 0usize);
    for k in order {
        let (off, at, ref what) = f.fixes[k];
        let o = (off as usize).min(d.len());
        line += memchr::memchr_iter(b'\n', &d[pos..o]).count() as u64;
        if let Some(p) = memchr::memrchr(b'\n', &d[pos..o]) {
            ls = pos + p + 1;
        }
        pos = o;
        let col = String::from_utf8_lossy(&d[ls..o]).chars().count() as u64 + 1;
        fixes[k] = Some(Fix { offset: off, line, col, at, what: what.clone() });
    }
    let mut fixes: Vec<Fix> = fixes.into_iter().flatten().collect();
    fixes.sort_by_key(|f| f.offset);
    Ok(Some((f.out, fixes)))
}

/// Место ошибки: строка, позиция и несколько строк вокруг с отметкой `^`.
#[derive(Clone, Debug)]
pub struct ErrorContext {
    pub line: u64,
    pub col: u64,
    /// Строки текста с номерами; под строкой с ошибкой — `^`.
    pub snippet: String,
}

/// Показать `around` строк до и после места `offset`. Длинные строки
/// обрезаются вокруг позиции ошибки.
pub fn context(d: &[u8], offset: u64, around: usize) -> ErrorContext {
    const WIDTH: usize = 100;
    let off = (offset as usize).min(d.len());
    let (line, col) = line_col(d, off as u64);
    // начало строки с ошибкой и строки до неё
    let ls = memchr::memrchr(b'\n', &d[..off]).map(|p| p + 1).unwrap_or(0);
    let mut start = ls;
    for _ in 0..around {
        if start == 0 {
            break;
        }
        start = memchr::memrchr(b'\n', &d[..start - 1]).map(|p| p + 1).unwrap_or(0);
    }
    let first_line = line - memchr::memchr_iter(b'\n', &d[start..ls]).count() as u64;
    let num_w = (line + around as u64).to_string().len();
    let mut out = String::new();
    let mut pos = start;
    let mut n = first_line;
    // окно по символам для длинных строк — одно на все строки, чтобы ^ совпадал
    let col0 = (col as usize).saturating_sub(1);
    let skip = col0.saturating_sub(WIDTH * 2 / 3);
    let mut after = 0usize;
    while pos <= d.len() {
        let e = memchr::memchr(b'\n', &d[pos..]).map(|p| pos + p).unwrap_or(d.len());
        let text = String::from_utf8_lossy(&d[pos..e]);
        let text = text.trim_end_matches('\r');
        let chars: Vec<char> = text.chars().map(|c| if c == '\t' { ' ' } else if c.is_control() { '·' } else { c }).collect();
        let from = skip.min(chars.len());
        let to = (from + WIDTH).min(chars.len());
        let mut shown: String = chars[from..to].iter().collect();
        if from > 0 {
            shown.insert(0, '…');
        }
        if to < chars.len() {
            shown.push('…');
        }
        let mark = if n == line { ">" } else { " " };
        out.push_str(&format!("{mark}{n:>num_w$} | {shown}\n"));
        if n == line {
            let lead = if from > 0 { 1 } else { 0 };
            let spaces = col0.saturating_sub(from) + lead;
            out.push_str(&format!(" {:>num_w$} | {}^\n", "", " ".repeat(spaces)));
        }
        if n > line {
            after += 1;
        }
        if after >= around || e >= d.len() {
            break;
        }
        pos = e + 1;
        n += 1;
    }
    ErrorContext { line, col, snippet: out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(s: &str) -> (String, Vec<Fix>) {
        let (o, f) = repair(s.as_bytes(), &mut |_, _| true).unwrap().unwrap_or_else(|| panic!("not repaired: {s}"));
        (String::from_utf8(o).unwrap(), f)
    }

    fn val(s: &str) -> serde_json::Value {
        let (o, _) = fixed(s);
        serde_json::from_str(&o).unwrap_or_else(|e| panic!("{e}: {o}"))
    }

    #[test]
    fn commas() {
        assert_eq!(val(r#"{"a": 1 "b": 2}"#), serde_json::json!({"a": 1, "b": 2}));
        assert_eq!(val(r#"[1, 2, ]"#), serde_json::json!([1, 2]));
        assert_eq!(val(r#"{"a": 1,}"#), serde_json::json!({"a": 1}));
        assert_eq!(val(r#"[1,,2]"#), serde_json::json!([1, 2]));
        assert_eq!(val("[\n  {\"a\": 1}\n  {\"a\": 2}\n]"), serde_json::json!([{"a": 1}, {"a": 2}]));
    }

    #[test]
    fn truncated() {
        assert_eq!(val(r#"{"a": [1, 2, {"b": "tex"#), serde_json::json!({"a": [1, 2, {"b": "tex"}]}));
        assert_eq!(val(r#"{"a": "#), serde_json::json!({"a": null}));
        assert_eq!(val(r#"{"a""#), serde_json::json!({"a": null}));
        assert_eq!(val(r#"[1, 2,"#), serde_json::json!([1, 2]));
        let (_, f) = fixed(r#"{"a": [1"#);
        assert_eq!(f.len(), 2);
        assert!(f.iter().all(|x| x.line == 1 && x.col == 9));
    }

    #[test]
    fn literals_and_quotes() {
        assert_eq!(val("{a: 'x', b: True, c: None, d: NaN, e: +1, f: .5, g: 0x10, h: 007}"), serde_json::json!({"a": "x", "b": true, "c": null, "d": null, "e": 1, "f": 0.5, "g": 16, "h": 7}));
        assert_eq!(val("{\"a\": \"line\nbreak\", \"b\": \"c:\\d\"}"), serde_json::json!({"a": "line\nbreak", "b": "c:\\d"}));
        assert_eq!(val("{\"a\": hello}"), serde_json::json!({"a": "hello"}));
    }

    #[test]
    fn brackets_and_junk() {
        assert_eq!(val(r#"{"a": [1, 2}"#), serde_json::json!({"a": [1, 2]}));
        assert_eq!(val(r#"[1, 2}"#), serde_json::json!([1, 2]));
        assert_eq!(val("{\"a\": 1,\n \"b\": [1, 2,\n \"c\": \"x"), serde_json::json!({"a": 1, "b": [1, 2], "c": "x"}));
        assert_eq!(val(r#"{"b": ["x" "c": 1}"#), serde_json::json!({"b": ["x"], "c": 1}));
        assert_eq!(val(r#"{"a": 1}}"#), serde_json::json!({"a": 1}));
        assert_eq!(val(r#"callback({"a": 1});"#), serde_json::json!({"a": 1}));
        assert_eq!(val("// c\n{\"a\": 1 /* x */, \"b\" 2}"), serde_json::json!({"a": 1, "b": 2}));
    }

    #[test]
    fn positions() {
        let (_, f) = fixed("{\n  \"a\": 1\n  \"b\": 2\n}");
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].line, f[0].col), (3, 3));
        assert!(f[0].describe().contains('3'));
    }

    #[test]
    fn valid_is_untouched() {
        assert!(repair(br#"{"a": [1, 2]}"#, &mut |_, _| true).unwrap().is_none());
    }

    #[test]
    fn ctx() {
        let d = b"{\n  \"a\": 1,\n  \"b\": @,\n  \"c\": 3\n}\n";
        let c = context(d, 19, 1);
        assert_eq!((c.line, c.col), (3, 8));
        let lines: Vec<&str> = c.snippet.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[1].starts_with(">3 |"));
        assert_eq!(lines[2].find('^'), lines[1].find('@'));
    }
}
