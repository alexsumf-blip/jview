//! Однопроходный индексатор JSON.
//!
//! Идея: не строим дерево объектов. Запоминаем только «большие» контейнеры
//! (>= BIG байт) и в них — контрольные точки (номер ребёнка -> смещение)
//! примерно каждые CP_BYTES байт. Всё мелкое разбирается на лету при
//! раскрытии узла — это максимум несколько КБ работы.
//!
//! Память индекса ограничена примерно (глубина * размер_файла / 4096) * 16 байт
//! даже в худшем случае (миллионы крошечных объектов).

use memchr::memchr2;

/// Контейнеры меньше этого размера не индексируются (сканируются на лету).
pub const BIG: u64 = 4096;
/// Шаг контрольных точек внутри большого контейнера, в байтах.
pub const CP_BYTES: u64 = 4096;
/// Как часто вызывать колбэк прогресса.
pub(crate) const REPORT_EVERY: usize = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CKind {
    Object = 0,
    Array = 1,
    /// Виртуальный корень: последовательность значений верхнего уровня
    /// (одно значение для обычного JSON, много — для NDJSON / JSON Lines).
    Document = 2,
    /// Элемент XML: дети — атрибуты, затем содержимое.
    Element = 3,
}

#[derive(Clone, Copy, Debug)]
pub struct Checkpoint {
    /// Номер ребёнка.
    pub index: u64,
    /// Смещение начала ребёнка (ключа для объекта, значения для массива).
    pub offset: u64,
}

#[derive(Clone, Debug)]
pub struct BigContainer {
    pub start: u64,
    /// Смещение сразу после закрывающей скобки (или граница ошибки).
    pub end: u64,
    pub child_count: u64,
    pub cp_start: u64,
    pub cp_len: u32,
    pub kind: CKind,
    /// Контейнер не закрыт из-за ошибки/обрыва файла.
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct ParseError {
    pub offset: u64,
    pub message: String,
}

#[derive(Debug)]
pub struct Cancelled;

pub struct Index {
    /// Большие контейнеры, отсортированы по `start`. Корень сюда не входит.
    pub containers: Vec<BigContainer>,
    pub checkpoints: Vec<Checkpoint>,
    pub root: BigContainer,
    pub error: Option<ParseError>,
    /// Всё, что после `limit`, не показывается (конец файла или место ошибки).
    pub limit: u64,
    pub max_depth: u32,
    /// Документ XML (иначе JSON).
    pub xml: bool,
}

impl Index {
    pub fn memory_bytes(&self) -> usize {
        self.containers.capacity() * std::mem::size_of::<BigContainer>()
            + self.checkpoints.capacity() * std::mem::size_of::<Checkpoint>()
    }

    /// Большой контейнер, начинающийся ровно в `pos`.
    pub fn big_at(&self, pos: u64) -> Option<&BigContainer> {
        let i = self.containers.partition_point(|c| c.start < pos);
        self.containers.get(i).filter(|c| c.start == pos)
    }

    pub fn cps(&self, c: &BigContainer) -> &[Checkpoint] {
        let s = c.cp_start as usize;
        &self.checkpoints[s..s + c.cp_len as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    ObjKey,
    ObjColon,
    ObjValue,
    ObjAfter,
    ArrValue,
    ArrAfter,
    DocValue,
}

pub(crate) struct Frame {
    pub(crate) start: u64,
    pub(crate) kind: CKind,
    state: St,
    pub(crate) count: u64,
    pub(crate) last_cp: u64,
    pub(crate) cp_base: usize,
}

impl Frame {
    pub(crate) fn new(start: u64, kind: CKind, count: u64, cp_base: usize) -> Frame {
        Frame { start, kind, state: St::DocValue, count, last_cp: start, cp_base }
    }
}

#[inline(always)]
pub(crate) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t')
}

/// `data[i] == '"'`. Возвращает смещение после закрывающей кавычки.
#[inline]
pub(crate) fn skip_string(data: &[u8], i: usize) -> Option<usize> {
    let n = data.len();
    let mut j = i + 1;
    loop {
        if j >= n {
            return None;
        }
        match memchr2(b'"', b'\\', &data[j..]) {
            None => return None,
            Some(k) => {
                j += k;
                if data[j] == b'"' {
                    return Some(j + 1);
                }
                j += 2;
            }
        }
    }
}

#[inline(always)]
fn is_num_byte(b: u8) -> bool {
    matches!(b, b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
}

fn after_state(kind: CKind) -> St {
    match kind {
        CKind::Object => St::ObjAfter,
        CKind::Array => St::ArrAfter,
        CKind::Document | CKind::Element => St::DocValue,
    }
}

#[inline(always)]
pub(crate) fn begin_child(f: &mut Frame, off: u64, cps: &mut Vec<Checkpoint>) {
    if off - f.last_cp >= CP_BYTES {
        cps.push(Checkpoint { index: f.count, offset: off });
        f.last_cp = off;
    }
    f.count += 1;
}

pub(crate) struct Out {
    pub(crate) containers: Vec<BigContainer>,
    pub(crate) checkpoints: Vec<Checkpoint>,
}

pub(crate) fn finish(f: Frame, end: u64, truncated: bool, cps: &mut Vec<Checkpoint>, out: &mut Out) -> BigContainer {
    let seg = &cps[f.cp_base..];
    let c = BigContainer {
        start: f.start,
        end,
        child_count: f.count,
        cp_start: out.checkpoints.len() as u64,
        cp_len: seg.len() as u32,
        kind: f.kind,
        truncated,
    };
    out.checkpoints.extend_from_slice(seg);
    cps.truncate(f.cp_base);
    c
}

pub(crate) fn close_frame(f: Frame, end: u64, truncated: bool, cps: &mut Vec<Checkpoint>, out: &mut Out) {
    if end - f.start >= BIG {
        let c = finish(f, end, truncated, cps, out);
        out.containers.push(c);
    } else {
        cps.truncate(f.cp_base);
    }
}

/// Строит индекс. `progress(сделано, всего)` возвращает false для отмены.
pub fn build(data: &[u8], progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Index, Cancelled> {
    let n = data.len();
    let total = n as u64;
    let mut stack: Vec<Frame> = Vec::with_capacity(64);
    stack.push(Frame { start: 0, kind: CKind::Document, state: St::DocValue, count: 0, last_cp: 0, cp_base: 0 });
    let mut cps: Vec<Checkpoint> = Vec::new();
    let mut out = Out { containers: Vec::new(), checkpoints: Vec::new() };
    let mut error: Option<ParseError> = None;
    let mut max_depth = 0u32;
    let mut next_report = REPORT_EVERY;
    let mut i = 0usize;

    macro_rules! fail {
        ($msg:expr) => {{
            error = Some(ParseError { offset: i as u64, message: $msg.to_string() });
            break;
        }};
    }

    loop {
        while i < n && is_ws(data[i]) {
            i += 1;
        }
        if i >= next_report {
            if !progress(i as u64, total) {
                return Err(Cancelled);
            }
            next_report = i + REPORT_EVERY;
        }
        if i >= n {
            break;
        }
        let c = data[i];
        let ti = stack.len() - 1;
        let state = stack[ti].state;
        match state {
            St::ObjKey => {
                if c == b'"' {
                    begin_child(&mut stack[ti], i as u64, &mut cps);
                    match skip_string(data, i) {
                        Some(e) => i = e,
                        None => fail!(crate::tr!("незакритий рядок", "незакрытая строка", "unterminated string")),
                    }
                    stack[ti].state = St::ObjColon;
                } else if c == b'}' {
                    let f = stack.pop().unwrap();
                    close_frame(f, i as u64 + 1, false, &mut cps, &mut out);
                    i += 1;
                } else {
                    fail!(crate::tr!("очікувався ключ у лапках або '}}'", "ожидался ключ в кавычках или '}}'", "expected a quoted key or '}}'"));
                }
            }
            St::ObjColon => {
                if c == b':' {
                    stack[ti].state = St::ObjValue;
                    i += 1;
                } else {
                    fail!(crate::tr!("очікувалось ':'", "ожидалось ':'", "expected ':'"));
                }
            }
            St::ObjAfter => {
                if c == b',' {
                    stack[ti].state = St::ObjKey;
                    i += 1;
                } else if c == b'}' {
                    let f = stack.pop().unwrap();
                    close_frame(f, i as u64 + 1, false, &mut cps, &mut out);
                    i += 1;
                } else {
                    fail!(crate::tr!("очікувалось ',' або '}}'", "ожидалось ',' или '}}'", "expected ',' or '}}'"));
                }
            }
            St::ArrAfter => {
                if c == b',' {
                    stack[ti].state = St::ArrValue;
                    i += 1;
                } else if c == b']' {
                    let f = stack.pop().unwrap();
                    close_frame(f, i as u64 + 1, false, &mut cps, &mut out);
                    i += 1;
                } else {
                    fail!(crate::tr!("очікувалось ',' або ']'", "ожидалось ',' или ']'", "expected ',' or ']'"));
                }
            }
            St::ArrValue | St::ObjValue | St::DocValue => {
                if c == b']' && state == St::ArrValue {
                    // пустой массив или висячая запятая — прощаем
                    let f = stack.pop().unwrap();
                    close_frame(f, i as u64 + 1, false, &mut cps, &mut out);
                    i += 1;
                    continue;
                }
                if state != St::ObjValue {
                    begin_child(&mut stack[ti], i as u64, &mut cps);
                }
                let kind = stack[ti].kind;
                stack[ti].state = after_state(kind);
                match c {
                    b'{' | b'[' => {
                        let (k, st) = if c == b'{' { (CKind::Object, St::ObjKey) } else { (CKind::Array, St::ArrValue) };
                        stack.push(Frame { start: i as u64, kind: k, state: st, count: 0, last_cp: i as u64, cp_base: cps.len() });
                        max_depth = max_depth.max(stack.len() as u32 - 1);
                        i += 1;
                    }
                    b'"' => match skip_string(data, i) {
                        Some(e) => i = e,
                        None => fail!(crate::tr!("незакритий рядок", "незакрытая строка", "unterminated string")),
                    },
                    b't' | b'f' | b'n' => {
                        let lit: &[u8] = match c {
                            b't' => b"true",
                            b'f' => b"false",
                            _ => b"null",
                        };
                        if data[i..].starts_with(lit) {
                            i += lit.len();
                        } else {
                            fail!(crate::tr!("невідоме слово (очікувалось true/false/null)", "неизвестное слово (ожидалось true/false/null)", "unknown word (expected true/false/null)"));
                        }
                    }
                    b'-' | b'0'..=b'9' => {
                        i += 1;
                        while i < n && is_num_byte(data[i]) {
                            i += 1;
                        }
                    }
                    _ => {
                        let ch = c as char;
                        fail!(crate::tr!("неочікуваний символ '{ch}'", "неожиданный символ '{ch}'", "unexpected character '{ch}'"))
                    }
                }
            }
        }
    }

    if error.is_none() && stack.len() > 1 {
        error = Some(ParseError { offset: n as u64, message: crate::tr!("неочікуваний кінець файлу (не закриті дужки)", "неожиданный конец файла (не закрыты скобки)", "unexpected end of file (unclosed brackets)") });
    }
    let limit = error.as_ref().map(|e| e.offset).unwrap_or(total);
    while stack.len() > 1 {
        let f = stack.pop().unwrap();
        close_frame(f, limit, true, &mut cps, &mut out);
    }
    let rootf = stack.pop().unwrap();
    let root = finish(rootf, limit, error.is_some(), &mut cps, &mut out);
    out.containers.sort_unstable_by_key(|c| c.start);
    out.containers.shrink_to_fit();
    out.checkpoints.shrink_to_fit();
    progress(total, total);
    Ok(Index { containers: out.containers, checkpoints: out.checkpoints, root, error, limit, max_depth, xml: false })
}
