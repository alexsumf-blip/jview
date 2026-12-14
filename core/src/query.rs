//! Запросы JSONPath (для JSON) и XPath (для XML) по ленивому дереву.
//!
//! Поддерживается практичное подмножество.
//!
//! JSONPath: `$`, `.ключ`, `['ключ']`, `[0]`, `[-1]`, `[*]`, `.*`, `..ключ`, `..*`,
//! `[0,2]`, `['a','b']`, `[1:10:2]`, фильтры `[?(@.price < 10 && @.tag == 'x')]`,
//! `[?@.isbn]`, `!`, скобки, `length(@.x)`, сравнение строк, чисел, true/false/null.
//! Для NDJSON `$` — последовательность строк: `$[5]`, `$[*].id`, `$..id`.
//!
//! XPath: `/a/b`, `//b`, `*`, `@имя`, `@*`, `text()`, `node()`, `comment()`, `.`,
//! предикаты `[3]`, `[last()]`, `[last()-1]`, `[@id]`, `[@id='5']`, `[title='X']`,
//! `[price > 10]`, `[contains(@a, 'x')]`, `[starts-with(name, 'A')]`, `and`, `or`, `not()`.
//! Путь без `/` в начале ищется везде (как `//`).
//!
//! Обход потоковый: дети читаются порциями, память не растёт с размером файла.

use crate::node::{Child, ContainerInfo, ValueKind, View};
use crate::search::{Hit, SearchEnd};
use crate::tr;
use std::cell::RefCell;

const BATCH: usize = 2048;
const MAX_NESTING: usize = 3000;
/// Сколько текста собирать для сравнения строкового значения элемента XML.
const TEXT_CAP: usize = 1 << 20;

// ============================================================ общее

#[derive(Clone, Debug, PartialEq)]
enum Lit {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    fn holds(self, o: std::cmp::Ordering) -> bool {
        use std::cmp::Ordering::*;
        match self {
            Op::Eq => o == Equal,
            Op::Ne => o != Equal,
            Op::Lt => o == Less,
            Op::Le => o != Greater,
            Op::Gt => o == Greater,
            Op::Ge => o != Less,
        }
    }
}

/// Остановка обхода: найдено достаточно или отмена.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Limit(u64),
    Cancelled,
    /// Внутренняя: собрано достаточно для подзапроса.
    Enough,
}

type Flow = Result<(), Stop>;

/// Узел обхода: документ целиком или значение.
#[derive(Clone, Debug)]
enum QNode {
    Doc,
    Val(Child),
}

fn is_container(k: ValueKind) -> bool {
    matches!(k, ValueKind::Object | ValueKind::Array | ValueKind::Element)
}

fn info_of(v: &View, n: &QNode) -> Option<ContainerInfo> {
    match n {
        QNode::Doc => Some(v.root()),
        QNode::Val(c) if is_container(c.kind) => Some(v.container(c.value.start)),
        _ => None,
    }
}

/// Все дети узла по порядку, порциями.
fn each_child(v: &View, n: &QNode, f: &mut dyn FnMut(&Child) -> Flow) -> Flow {
    let Some(c) = info_of(v, n) else { return Ok(()) };
    let mut from = 0u64;
    loop {
        let kids = v.children(&c, from, BATCH);
        for k in &kids {
            f(k)?;
        }
        if kids.len() < BATCH {
            return Ok(());
        }
        from = kids.last().unwrap().index + 1;
    }
}

struct Lexer<'a> {
    s: &'a [char],
    i: usize,
}

impl<'a> Lexer<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn peek_raw(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eat_str(&mut self, t: &str) -> bool {
        self.ws();
        let tc: Vec<char> = t.chars().collect();
        if self.s[self.i..].starts_with(&tc) {
            self.i += tc.len();
            true
        } else {
            false
        }
    }
    fn at_end(&mut self) -> bool {
        self.peek().is_none()
    }
    fn err(&self, what: &str) -> String {
        let pos = self.i + 1;
        let near: String = self.s[self.i.min(self.s.len())..].iter().take(12).collect();
        if near.is_empty() {
            tr!("{what} (кінець запиту)", "{what} (конец запроса)", "{what} (end of query)")
        } else {
            tr!("{what} (символ {pos}: «{near}»)", "{what} (символ {pos}: «{near}»)", "{what} (char {pos}: “{near}”)")
        }
    }
    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) { Ok(()) } else { Err(self.err(&tr!("очікувалось «{c}»", "ожидалось «{c}»", "expected “{c}”"))) }
    }
    /// Строка в кавычках ' или ".
    fn string(&mut self) -> Result<String, String> {
        let q = self.peek().unwrap_or(' ');
        if q != '\'' && q != '"' {
            return Err(self.err(&tr!("очікувався рядок у лапках", "ожидалась строка в кавычках", "expected a quoted string")));
        }
        self.i += 1;
        let mut out = String::new();
        while let Some(c) = self.peek_raw() {
            self.i += 1;
            if c == q {
                return Ok(out);
            }
            if c == '\\' {
                if let Some(e) = self.peek_raw() {
                    self.i += 1;
                    out.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        'u' => {
                            let h: String = self.s[self.i..].iter().take(4).collect();
                            match u32::from_str_radix(&h, 16).ok().and_then(char::from_u32) {
                                Some(ch) if h.len() == 4 => {
                                    self.i += 4;
                                    ch
                                }
                                _ => 'u',
                            }
                        }
                        other => other,
                    });
                }
                continue;
            }
            out.push(c);
        }
        Err(self.err(&tr!("незакритий рядок", "незакрытая строка", "unterminated string")))
    }
    fn number(&mut self) -> Option<f64> {
        self.ws();
        let st = self.i;
        let mut j = self.i;
        if self.s.get(j) == Some(&'-') {
            j += 1;
        }
        let digits = j;
        while j < self.s.len() && (self.s[j].is_ascii_digit() || matches!(self.s[j], '.' | 'e' | 'E') || (matches!(self.s[j], '+' | '-') && matches!(self.s[j - 1], 'e' | 'E'))) {
            j += 1;
        }
        if j == digits {
            return None;
        }
        let t: String = self.s[st..j].iter().collect();
        let n = t.parse().ok()?;
        self.i = j;
        Some(n)
    }
    fn int(&mut self) -> Option<i64> {
        self.ws();
        let st = self.i;
        let mut j = self.i;
        if self.s.get(j) == Some(&'-') {
            j += 1;
        }
        let d = j;
        while j < self.s.len() && self.s[j].is_ascii_digit() {
            j += 1;
        }
        if j == d {
            return None;
        }
        let t: String = self.s[st..j].iter().collect();
        self.i = j;
        t.parse().ok()
    }
    /// Имя: буквы, цифры, _ - $ (и : . для XML).
    fn name(&mut self, xml: bool) -> String {
        let st = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_alphanumeric() || c == '_' || c == '$' || (xml && matches!(c, '-' | ':' | '.')) || (!xml && c == '-') {
                self.i += 1;
            } else {
                break;
            }
        }
        self.s[st..self.i].iter().collect()
    }
}

/// Значение для сравнения.
fn cmp_lit(a: &Lit, b: &Lit, op: Op) -> bool {
    match (a, b) {
        (Lit::Num(x), Lit::Num(y)) => x.partial_cmp(y).is_some_and(|o| op.holds(o)),
        (Lit::Str(x), Lit::Str(y)) => op.holds(x.cmp(y)),
        (Lit::Bool(x), Lit::Bool(y)) => matches!(op, Op::Eq | Op::Ne) && op.holds(x.cmp(y)),
        (Lit::Null, Lit::Null) => matches!(op, Op::Eq | Op::Le | Op::Ge),
        _ => op == Op::Ne,
    }
}

fn parse_op(lx: &mut Lexer) -> Option<Op> {
    for (t, op) in [("==", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt), ("=", Op::Eq)] {
        if lx.eat_str(t) {
            return Some(op);
        }
    }
    None
}

// ============================================================ JSONPath

#[derive(Clone, Debug)]
enum Sel {
    Name(String),
    Index(i64),
    Wild,
    Slice(Option<i64>, Option<i64>, i64),
    Filter(Box<FExpr>),
}

#[derive(Clone, Debug)]
struct Seg {
    desc: bool,
    sels: Vec<Sel>,
}

#[derive(Clone, Debug)]
enum FVal {
    Lit(Lit),
    /// Путь от @ (или $, если `root`).
    Path { root: bool, segs: Vec<Seg> },
    Length(Box<FVal>),
}

#[derive(Clone, Debug)]
enum FExpr {
    Or(Box<FExpr>, Box<FExpr>),
    And(Box<FExpr>, Box<FExpr>),
    Not(Box<FExpr>),
    Exists(FVal),
    Cmp(FVal, Op, FVal),
}

fn jp_segments(lx: &mut Lexer, rel: bool) -> Result<Vec<Seg>, String> {
    let mut segs = Vec::new();
    loop {
        lx.ws();
        if lx.eat_str("..") {
            if lx.peek() == Some('[') {
                lx.i += 1;
                segs.push(Seg { desc: true, sels: jp_bracket(lx)? });
            } else if lx.eat('*') {
                segs.push(Seg { desc: true, sels: vec![Sel::Wild] });
            } else {
                let n = lx.name(false);
                if n.is_empty() {
                    return Err(lx.err(&tr!("після «..» очікувалось ім'я", "после «..» ожидалось имя", "expected a name after “..”")));
                }
                segs.push(Seg { desc: true, sels: vec![Sel::Name(n)] });
            }
        } else if lx.eat('.') {
            if lx.eat('*') {
                segs.push(Seg { desc: false, sels: vec![Sel::Wild] });
            } else {
                let n = lx.name(false);
                if n.is_empty() {
                    return Err(lx.err(&tr!("після «.» очікувалось ім'я", "после «.» ожидалось имя", "expected a name after “.”")));
                }
                segs.push(Seg { desc: false, sels: vec![Sel::Name(n)] });
            }
        } else if lx.peek() == Some('[') {
            lx.i += 1;
            segs.push(Seg { desc: false, sels: jp_bracket(lx)? });
        } else {
            let _ = rel;
            return Ok(segs);
        }
    }
}

/// Содержимое [...] после '['.
fn jp_bracket(lx: &mut Lexer) -> Result<Vec<Sel>, String> {
    let mut sels = Vec::new();
    loop {
        lx.ws();
        match lx.peek() {
            Some('\'') | Some('"') => sels.push(Sel::Name(lx.string()?)),
            Some('*') => {
                lx.i += 1;
                sels.push(Sel::Wild);
            }
            Some('?') => {
                lx.i += 1;
                let e = jp_filter(lx)?;
                sels.push(Sel::Filter(Box::new(e)));
            }
            _ => {
                let a = lx.int();
                if lx.eat(':') {
                    let b = lx.int();
                    let step = if lx.eat(':') { lx.int().unwrap_or(1) } else { 1 };
                    if step == 0 {
                        return Err(lx.err(&tr!("крок зрізу не може бути 0", "шаг среза не может быть 0", "slice step cannot be 0")));
                    }
                    sels.push(Sel::Slice(a, b, step));
                } else if let Some(a) = a {
                    sels.push(Sel::Index(a));
                } else {
                    return Err(lx.err(&tr!("незрозумілий вибір у [ ]", "непонятный выбор в [ ]", "unexpected selector in [ ]")));
                }
            }
        }
        if lx.eat(']') {
            return Ok(sels);
        }
        lx.expect(',')?;
    }
}

fn jp_filter(lx: &mut Lexer) -> Result<FExpr, String> {
    // [?(...)] и [?...] — оба вида
    jp_or(lx)
}

fn jp_or(lx: &mut Lexer) -> Result<FExpr, String> {
    let mut a = jp_and(lx)?;
    while lx.eat_str("||") {
        let b = jp_and(lx)?;
        a = FExpr::Or(Box::new(a), Box::new(b));
    }
    Ok(a)
}

fn jp_and(lx: &mut Lexer) -> Result<FExpr, String> {
    let mut a = jp_unary(lx)?;
    while lx.eat_str("&&") {
        let b = jp_unary(lx)?;
        a = FExpr::And(Box::new(a), Box::new(b));
    }
    Ok(a)
}

fn jp_unary(lx: &mut Lexer) -> Result<FExpr, String> {
    lx.ws();
    if lx.peek() == Some('!') && lx.s.get(lx.i + 1) != Some(&'=') {
        lx.i += 1;
        return Ok(FExpr::Not(Box::new(jp_unary(lx)?)));
    }
    if lx.eat('(') {
        let e = jp_or(lx)?;
        lx.expect(')')?;
        return Ok(e);
    }
    let a = jp_value(lx)?;
    match parse_op(lx) {
        Some(op) => {
            let b = jp_value(lx)?;
            Ok(FExpr::Cmp(a, op, b))
        }
        None => match a {
            FVal::Lit(_) => Err(lx.err(&tr!("очікувалось порівняння", "ожидалось сравнение", "expected a comparison"))),
            other => Ok(FExpr::Exists(other)),
        },
    }
}

fn jp_value(lx: &mut Lexer) -> Result<FVal, String> {
    lx.ws();
    match lx.peek() {
        Some('@') | Some('$') => {
            let root = lx.peek() == Some('$');
            lx.i += 1;
            Ok(FVal::Path { root, segs: jp_segments(lx, true)? })
        }
        Some('\'') | Some('"') => Ok(FVal::Lit(Lit::Str(lx.string()?))),
        _ => {
            if lx.eat_str("true") {
                return Ok(FVal::Lit(Lit::Bool(true)));
            }
            if lx.eat_str("false") {
                return Ok(FVal::Lit(Lit::Bool(false)));
            }
            if lx.eat_str("null") {
                return Ok(FVal::Lit(Lit::Null));
            }
            if lx.eat_str("length(") {
                let inner = jp_value(lx)?;
                lx.expect(')')?;
                return Ok(FVal::Length(Box::new(inner)));
            }
            match lx.number() {
                Some(n) => Ok(FVal::Lit(Lit::Num(n))),
                None => Err(lx.err(&tr!("очікувалось значення (@…, рядок, число)", "ожидалось значение (@…, строка, число)", "expected a value (@…, string, number)"))),
            }
        }
    }
}

/// Прогресс и отмена: вызывается с текущим смещением при обходе.
type Tick<'a> = RefCell<Box<dyn FnMut(u64) -> Flow + 'a>>;

struct Json<'a, 'v, 't> {
    v: &'a View<'v>,
    tick: &'a Tick<'t>,
    /// Первый узел для $ (единственное значение или документ NDJSON).
    root: QNode,
}

impl Json<'_, '_, '_> {
    fn tick(&self, pos: u64) -> Flow {
        (self.tick.borrow_mut())(pos)
    }

    fn key_is(&self, ch: &Child, name: &str) -> bool {
        let Some(k) = ch.key else { return false };
        let raw = self.v.raw(k);
        let inner = if raw.len() >= 2 { &raw[1..raw.len() - 1] } else { raw };
        if !inner.contains(&b'\\') {
            return inner == name.as_bytes();
        }
        self.v.key_text(ch).as_deref() == Some(name)
    }

    fn is_arrayish(&self, n: &QNode) -> bool {
        match n {
            QNode::Doc => true,
            QNode::Val(c) => c.kind == ValueKind::Array,
        }
    }

    fn select(&self, n: &QNode, sel: &Sel, f: &mut dyn FnMut(&Child) -> Flow) -> Flow {
        let v = self.v;
        match sel {
            Sel::Name(name) => {
                if matches!(n, QNode::Val(c) if c.kind == ValueKind::Object) {
                    each_child(v, n, &mut |c| {
                        self.tick(c.value.start)?;
                        if self.key_is(c, name) { f(c) } else { Ok(()) }
                    })?;
                }
                Ok(())
            }
            Sel::Wild => each_child(v, n, &mut |c| {
                self.tick(c.value.start)?;
                f(c)
            }),
            Sel::Index(i) => {
                if !self.is_arrayish(n) {
                    return Ok(());
                }
                let c = info_of(v, n).unwrap();
                let i = if *i < 0 { c.child_count as i64 + i } else { *i };
                if i >= 0 {
                    if let Some(ch) = v.children(&c, i as u64, 1).pop() {
                        self.tick(ch.value.start)?;
                        return f(&ch);
                    }
                }
                Ok(())
            }
            Sel::Slice(a, b, step) => {
                if !self.is_arrayish(n) {
                    return Ok(());
                }
                let c = info_of(v, n).unwrap();
                let len = c.child_count as i64;
                let norm = |x: i64| if x < 0 { (len + x).max(if *step > 0 { 0 } else { -1 }) } else { x.min(len) };
                if *step > 0 {
                    let (lo, hi) = (norm(a.unwrap_or(0)).max(0), norm(b.unwrap_or(len)));
                    if lo >= hi {
                        return Ok(());
                    }
                    let mut from = lo as u64;
                    while (from as i64) < hi {
                        let kids = v.children(&c, from, BATCH.min((hi - from as i64) as usize));
                        if kids.is_empty() {
                            break;
                        }
                        for k in &kids {
                            if (k.index as i64 - lo) % step == 0 {
                                self.tick(k.value.start)?;
                                f(k)?;
                            }
                        }
                        from = kids.last().unwrap().index + 1;
                    }
                } else {
                    let hi = a.map_or(len - 1, |x| if x < 0 { len + x } else { x.min(len - 1) });
                    let lo = b.map_or(-1, |x| if x < 0 { (len + x).max(-1) } else { x });
                    let mut i = hi;
                    while i > lo && i >= 0 {
                        if let Some(ch) = v.children(&c, i as u64, 1).pop() {
                            self.tick(ch.value.start)?;
                            f(&ch)?;
                        }
                        i += step;
                    }
                }
                Ok(())
            }
            Sel::Filter(e) => each_child(v, n, &mut |c| {
                self.tick(c.value.start)?;
                if self.test(e, c) { f(c) } else { Ok(()) }
            }),
        }
    }

    fn walk(&self, n: &QNode, segs: &[Seg], depth: usize, out: &mut dyn FnMut(&Child) -> Flow) -> Flow {
        let Some(seg) = segs.first() else { return Ok(()) };
        if depth > MAX_NESTING {
            return Ok(());
        }
        let rest = &segs[1..];
        for sel in &seg.sels {
            self.select(n, sel, &mut |c| if rest.is_empty() { out(c) } else { self.walk(&QNode::Val(c.clone()), rest, depth + 1, out) })?;
        }
        if seg.desc {
            each_child(self.v, n, &mut |c| {
                if is_container(c.kind) { self.walk(&QNode::Val(c.clone()), segs, depth + 1, out) } else { Ok(()) }
            })?;
        }
        Ok(())
    }

    /// Узлы по пути (не больше `max`).
    fn nodes(&self, start: &QNode, segs: &[Seg], max: usize) -> Vec<Child> {
        let mut got = Vec::new();
        if segs.is_empty() {
            if let QNode::Val(c) = start {
                got.push(c.clone());
            }
            return got;
        }
        let _ = self.walk(
            start,
            segs,
            0,
            &mut |c| {
                got.push(c.clone());
                if got.len() >= max { Err(Stop::Enough) } else { Ok(()) }
            },
        );
        got
    }

    fn lit_of(&self, c: &Child) -> Option<Lit> {
        let v = self.v;
        Some(match c.kind {
            ValueKind::String => Lit::Str(v.string_value(c.value, usize::MAX).0),
            ValueKind::Number => Lit::Num(std::str::from_utf8(v.raw(c.value)).ok()?.parse().ok()?),
            ValueKind::Bool => Lit::Bool(v.raw(c.value).starts_with(b"t")),
            ValueKind::Null => Lit::Null,
            _ => return None,
        })
    }

    /// Значение операнда: литерал или первый узел по пути.
    fn eval(&self, x: &FVal, at: &Child) -> (Option<Lit>, Option<Child>) {
        match x {
            FVal::Lit(l) => (Some(l.clone()), None),
            FVal::Path { root, segs } => {
                let start = if *root { self.root.clone() } else { QNode::Val(at.clone()) };
                match self.nodes(&start, segs, 1).pop() {
                    Some(c) => (self.lit_of(&c), Some(c)),
                    None => (None, None),
                }
            }
            FVal::Length(inner) => match self.eval(inner, at) {
                (Some(Lit::Str(s)), _) => (Some(Lit::Num(s.chars().count() as f64)), None),
                (_, Some(c)) if matches!(c.kind, ValueKind::Object | ValueKind::Array) => {
                    (Some(Lit::Num(self.v.container(c.value.start).child_count as f64)), None)
                }
                _ => (None, None),
            },
        }
    }

    fn test(&self, e: &FExpr, at: &Child) -> bool {
        match e {
            FExpr::Or(a, b) => self.test(a, at) || self.test(b, at),
            FExpr::And(a, b) => self.test(a, at) && self.test(b, at),
            FExpr::Not(a) => !self.test(a, at),
            FExpr::Exists(x) => {
                let (l, c) = self.eval(x, at);
                c.is_some() || (matches!(x, FVal::Length(_)) && l.is_some())
            }
            FExpr::Cmp(a, op, b) => {
                let (la, ca) = self.eval(a, at);
                let (lb, cb) = self.eval(b, at);
                match (la, lb) {
                    (Some(x), Some(y)) => cmp_lit(&x, &y, *op),
                    // пустой путь равен только пустому
                    (None, None) => {
                        let both_missing = ca.is_none() && cb.is_none();
                        let same_raw = match (&ca, &cb) {
                            (Some(x), Some(y)) => self.v.raw(x.value) == self.v.raw(y.value),
                            _ => false,
                        };
                        match op {
                            Op::Eq | Op::Le | Op::Ge => both_missing || same_raw,
                            Op::Ne => !(both_missing || same_raw),
                            _ => false,
                        }
                    }
                    _ => *op == Op::Ne,
                }
            }
        }
    }
}

// ============================================================ XPath

#[derive(Clone, Debug, PartialEq)]
enum Test {
    Name(String),
    AnyElement,
    Attr(String),
    AnyAttr,
    Text,
    Node,
    Comment,
    SelfNode,
}

#[derive(Clone, Debug)]
enum Pred {
    /// Номер (с 1) или last() - k.
    Pos(i64),
    Last(i64),
    Bool(XExpr),
}

#[derive(Clone, Debug)]
struct Step {
    desc: bool,
    test: Test,
    preds: Vec<Pred>,
}

#[derive(Clone, Debug)]
enum XVal {
    Lit(Lit),
    Path(Vec<Step>),
}

#[derive(Clone, Debug)]
enum XExpr {
    Or(Box<XExpr>, Box<XExpr>),
    And(Box<XExpr>, Box<XExpr>),
    Not(Box<XExpr>),
    Exists(Vec<Step>),
    Cmp(XVal, Op, XVal),
    Contains(XVal, XVal),
    StartsWith(XVal, XVal),
}

fn xp_steps(lx: &mut Lexer, absolute_ok: bool) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    let mut desc = false;
    lx.ws();
    if absolute_ok {
        if lx.eat_str("//") {
            desc = true;
        } else if lx.eat('/') {
        } else {
            desc = true; // «book/title» — искать везде
        }
    }
    loop {
        lx.ws();
        let test = if lx.eat('@') {
            if lx.eat('*') {
                Test::AnyAttr
            } else {
                let n = lx.name(true);
                if n.is_empty() {
                    return Err(lx.err(&tr!("після «@» очікувалось ім'я", "после «@» ожидалось имя", "expected a name after “@”")));
                }
                Test::Attr(n)
            }
        } else if lx.eat('*') {
            Test::AnyElement
        } else if lx.eat_str("text()") {
            Test::Text
        } else if lx.eat_str("node()") {
            Test::Node
        } else if lx.eat_str("comment()") {
            Test::Comment
        } else if lx.peek() == Some('.') && lx.s.get(lx.i + 1) != Some(&'.') {
            lx.i += 1;
            Test::SelfNode
        } else {
            let n = lx.name(true);
            if n.is_empty() {
                return Err(lx.err(&tr!("очікувалось ім'я елемента", "ожидалось имя элемента", "expected an element name")));
            }
            Test::Name(n)
        };
        let mut preds = Vec::new();
        while lx.eat('[') {
            preds.push(xp_pred(lx)?);
            lx.expect(']')?;
        }
        steps.push(Step { desc, test, preds });
        lx.ws();
        if lx.eat_str("//") {
            desc = true;
        } else if lx.peek() == Some('/') {
            lx.i += 1;
            desc = false;
        } else {
            return Ok(steps);
        }
    }
}

fn xp_pred(lx: &mut Lexer) -> Result<Pred, String> {
    let save = lx.i;
    if let Some(n) = lx.int() {
        if lx.peek() == Some(']') {
            return Ok(Pred::Pos(n));
        }
        lx.i = save;
    }
    if lx.eat_str("last()") {
        lx.ws();
        if lx.peek() == Some(']') {
            return Ok(Pred::Last(0));
        }
        if lx.eat('-') {
            if let Some(k) = lx.int() {
                if lx.peek() == Some(']') {
                    return Ok(Pred::Last(k));
                }
            }
        }
        lx.i = save;
    }
    Ok(Pred::Bool(xp_or(lx)?))
}

fn xp_word(lx: &mut Lexer, w: &str) -> bool {
    let save = lx.i;
    if lx.eat_str(w) {
        // целое слово
        if lx.peek_raw().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            lx.i = save;
            return false;
        }
        return true;
    }
    false
}

fn xp_or(lx: &mut Lexer) -> Result<XExpr, String> {
    let mut a = xp_and(lx)?;
    while xp_word(lx, "or") {
        let b = xp_and(lx)?;
        a = XExpr::Or(Box::new(a), Box::new(b));
    }
    Ok(a)
}

fn xp_and(lx: &mut Lexer) -> Result<XExpr, String> {
    let mut a = xp_unary(lx)?;
    while xp_word(lx, "and") {
        let b = xp_unary(lx)?;
        a = XExpr::And(Box::new(a), Box::new(b));
    }
    Ok(a)
}

fn xp_unary(lx: &mut Lexer) -> Result<XExpr, String> {
    if lx.eat_str("not(") {
        let e = xp_or(lx)?;
        lx.expect(')')?;
        return Ok(XExpr::Not(Box::new(e)));
    }
    for (f, contains) in [("contains(", true), ("starts-with(", false)] {
        if lx.eat_str(f) {
            let a = xp_value(lx)?;
            lx.expect(',')?;
            let b = xp_value(lx)?;
            lx.expect(')')?;
            return Ok(if contains { XExpr::Contains(a, b) } else { XExpr::StartsWith(a, b) });
        }
    }
    if lx.eat('(') {
        let e = xp_or(lx)?;
        lx.expect(')')?;
        return Ok(e);
    }
    let a = xp_value(lx)?;
    match parse_op(lx) {
        Some(Op::Eq) if lx.s.get(lx.i.wrapping_sub(2)) == Some(&'=') && lx.s.get(lx.i.wrapping_sub(1)) == Some(&'=') => {
            Err(lx.err(&tr!("у XPath рівність пишеться «=»", "в XPath равенство пишется «=»", "XPath uses “=” for equality")))
        }
        Some(op) => Ok(XExpr::Cmp(a, op, xp_value(lx)?)),
        None => match a {
            XVal::Path(p) => Ok(XExpr::Exists(p)),
            XVal::Lit(_) => Err(lx.err(&tr!("очікувалось порівняння", "ожидалось сравнение", "expected a comparison"))),
        },
    }
}

fn xp_value(lx: &mut Lexer) -> Result<XVal, String> {
    lx.ws();
    match lx.peek() {
        Some('\'') | Some('"') => Ok(XVal::Lit(Lit::Str(lx.string()?))),
        Some(c) if c.is_ascii_digit() || c == '-' => match lx.number() {
            Some(n) => Ok(XVal::Lit(Lit::Num(n))),
            None => Err(lx.err(&tr!("очікувалось число", "ожидалось число", "expected a number"))),
        },
        _ => Ok(XVal::Path(xp_steps(lx, false)?)),
    }
}

struct Xml<'a, 'v, 't> {
    v: &'a View<'v>,
    tick: &'a Tick<'t>,
}

impl Xml<'_, '_, '_> {
    fn tick(&self, pos: u64) -> Flow {
        (self.tick.borrow_mut())(pos)
    }

    fn matches(&self, t: &Test, c: &Child) -> bool {
        match t {
            Test::Name(n) => c.kind == ValueKind::Element && c.key.is_some_and(|k| self.v.raw(k) == n.as_bytes()),
            Test::AnyElement => c.kind == ValueKind::Element,
            Test::Attr(n) => c.kind == ValueKind::Attribute && c.key.is_some_and(|k| self.v.raw(k) == n.as_bytes()),
            Test::AnyAttr => c.kind == ValueKind::Attribute,
            Test::Text => matches!(c.kind, ValueKind::Text | ValueKind::CData),
            Test::Node => c.kind != ValueKind::Attribute,
            Test::Comment => c.kind == ValueKind::Comment,
            Test::SelfNode => true,
        }
    }

    /// Строковое значение: текст атрибута/узла или весь текст внутри элемента.
    fn string_value(&self, c: &Child) -> String {
        if c.kind != ValueKind::Element {
            return crate::xml::node_text(self.v, c, TEXT_CAP).0;
        }
        let mut out = String::new();
        let _ = self.collect_text(&QNode::Val(c.clone()), &mut out, 0);
        out
    }

    fn collect_text(&self, n: &QNode, out: &mut String, depth: usize) -> Flow {
        if depth > MAX_NESTING {
            return Ok(());
        }
        each_child(self.v, n, &mut |c| {
            if out.len() >= TEXT_CAP {
                return Err(Stop::Enough);
            }
            match c.kind {
                ValueKind::Text | ValueKind::CData => {
                    out.push_str(&crate::xml::node_text(self.v, c, TEXT_CAP).0);
                    Ok(())
                }
                ValueKind::Element => self.collect_text(&QNode::Val(c.clone()), out, depth + 1),
                _ => Ok(()),
            }
        })
    }

    fn test(&self, e: &XExpr, at: &Child) -> bool {
        match e {
            XExpr::Or(a, b) => self.test(a, at) || self.test(b, at),
            XExpr::And(a, b) => self.test(a, at) && self.test(b, at),
            XExpr::Not(a) => !self.test(a, at),
            XExpr::Exists(p) => !self.nodes(at, p, 1).is_empty(),
            XExpr::Cmp(a, op, b) => {
                let (xa, xb) = (self.values(a, at), self.values(b, at));
                let numeric = matches!(a, XVal::Lit(Lit::Num(_))) || matches!(b, XVal::Lit(Lit::Num(_))) || !matches!(op, Op::Eq | Op::Ne);
                xa.iter().any(|x| {
                    xb.iter().any(|y| {
                        if numeric {
                            match (x.trim().parse::<f64>(), y.trim().parse::<f64>()) {
                                (Ok(p), Ok(q)) => p.partial_cmp(&q).is_some_and(|o| op.holds(o)),
                                _ => false,
                            }
                        } else {
                            op.holds(x.as_str().cmp(y.as_str()))
                        }
                    })
                })
            }
            XExpr::Contains(a, b) => self.first(a, at).contains(&self.first(b, at)),
            XExpr::StartsWith(a, b) => self.first(a, at).starts_with(&self.first(b, at)),
        }
    }

    fn values(&self, x: &XVal, at: &Child) -> Vec<String> {
        match x {
            XVal::Lit(Lit::Str(s)) => vec![s.clone()],
            XVal::Lit(Lit::Num(n)) => vec![n.to_string()],
            XVal::Lit(_) => vec![],
            XVal::Path(p) => self.nodes(at, p, 1000).iter().map(|c| self.string_value(c)).collect(),
        }
    }

    fn first(&self, x: &XVal, at: &Child) -> String {
        self.values(x, at).into_iter().next().unwrap_or_default()
    }

    /// Узлы по относительному пути от `at` (не больше `max`).
    fn nodes(&self, at: &Child, steps: &[Step], max: usize) -> Vec<Child> {
        let mut got = Vec::new();
        let _ = self.walk(
            &QNode::Val(at.clone()),
            steps,
            0,
            &mut |c| {
                got.push(c.clone());
                if got.len() >= max { Err(Stop::Enough) } else { Ok(()) }
            },
        );
        got
    }

    /// Дети `n`, подходящие под шаг (с предикатами), по порядку.
    fn step_children(&self, n: &QNode, st: &Step, f: &mut dyn FnMut(&Child) -> Flow) -> Flow {
        if st.test == Test::SelfNode {
            if let QNode::Val(c) = n {
                if st.preds.iter().all(|p| matches!(p, Pred::Bool(e) if self.test(e, c)) || matches!(p, Pred::Pos(1) | Pred::Last(0))) {
                    return f(c);
                }
            }
            return Ok(());
        }
        // для last() нужно знать, сколько всего на каждом этапе фильтрации
        let needs_count = st.preds.iter().any(|p| matches!(p, Pred::Last(_)));
        let totals: Vec<u64> = if needs_count {
            let mut t = vec![0u64; st.preds.len() + 1];
            let mut pos = vec![0u64; st.preds.len()];
            each_child(self.v, n, &mut |c| {
                if !self.matches(&st.test, c) {
                    return Ok(());
                }
                t[0] += 1;
                for (i, p) in st.preds.iter().enumerate() {
                    pos[i] += 1;
                    let ok = match p {
                        Pred::Pos(k) => pos[i] as i64 == *k,
                        Pred::Last(_) => true, // точный счёт после last() не нужен для одиночного last()
                        Pred::Bool(e) => self.test(e, c),
                    };
                    if !ok {
                        return Ok(());
                    }
                    t[i + 1] += 1;
                }
                Ok(())
            })?;
            t
        } else {
            Vec::new()
        };
        let mut pos = vec![0u64; st.preds.len()];
        each_child(self.v, n, &mut |c| {
            self.tick(c.value.start)?;
            if !self.matches(&st.test, c) {
                return Ok(());
            }
            for (i, p) in st.preds.iter().enumerate() {
                pos[i] += 1;
                let ok = match p {
                    Pred::Pos(k) => pos[i] as i64 == *k,
                    Pred::Last(k) => pos[i] as i64 == totals[i] as i64 - k,
                    Pred::Bool(e) => self.test(e, c),
                };
                if !ok {
                    return Ok(());
                }
            }
            f(c)
        })
    }

    fn walk(&self, n: &QNode, steps: &[Step], depth: usize, out: &mut dyn FnMut(&Child) -> Flow) -> Flow {
        let Some(st) = steps.first() else { return Ok(()) };
        if depth > MAX_NESTING {
            return Ok(());
        }
        let rest = &steps[1..];
        self.step_children(n, st, &mut |c| if rest.is_empty() { out(c) } else { self.walk(&QNode::Val(c.clone()), rest, depth + 1, out) })?;
        if st.desc {
            each_child(self.v, n, &mut |c| if c.kind == ValueKind::Element { self.walk(&QNode::Val(c.clone()), steps, depth + 1, out) } else { Ok(()) })?;
        }
        Ok(())
    }
}

// ============================================================ запуск

#[derive(Clone, Debug)]
enum Compiled {
    Json(Vec<Seg>),
    Xml(Vec<Step>),
}

/// Разобранный запрос.
#[derive(Clone, Debug)]
pub struct Query(Compiled);

/// Разобрать запрос: JSONPath для JSON, XPath для XML.
pub fn parse(q: &str, xml: bool) -> Result<Query, String> {
    let chars: Vec<char> = q.trim().chars().collect();
    let mut lx = Lexer { s: &chars, i: 0 };
    if chars.is_empty() {
        return Err(tr!("порожній запит", "пустой запрос", "empty query"));
    }
    let c = if xml {
        Compiled::Xml(xp_steps(&mut lx, true)?)
    } else {
        // «$» можно не писать: «.users[0]», «users[0]», «..id»
        lx.eat('$');
        if lx.peek().is_some_and(|c| c.is_alphabetic() || c == '_') {
            let n = lx.name(false);
            let mut segs = vec![Seg { desc: false, sels: vec![Sel::Name(n)] }];
            segs.extend(jp_segments(&mut lx, false)?);
            Compiled::Json(segs)
        } else {
            Compiled::Json(jp_segments(&mut lx, false)?)
        }
    };
    if !lx.at_end() {
        return Err(lx.err(&tr!("зайвий текст у запиті", "лишний текст в запросе", "unexpected text in query")));
    }
    Ok(Query(c))
}

/// Выполнить запрос. Каждый найденный узел (начало значения) отдаётся в `on_hit`.
pub fn run(v: &View, q: &Query, max_results: usize, progress: &mut dyn FnMut(u64, u64) -> bool, on_hit: &mut dyn FnMut(Hit)) -> SearchEnd {
    let lim = v.idx.limit;
    let mut found = 0usize;
    let mut next_report = 0u64;
    let mut last_pos = 0u64;
    let r = {
        let tick: Tick = RefCell::new(Box::new(|pos: u64| -> Flow {
            // смещения при обходе идут почти по порядку; прогресс — по максимальному
            last_pos = last_pos.max(pos);
            if last_pos >= next_report {
                next_report = last_pos + (8 << 20);
                if !progress(last_pos.min(lim), lim) {
                    return Err(Stop::Cancelled);
                }
            }
            Ok(())
        }));
        let mut emit = |c: &Child| -> Flow {
            on_hit(Hit { offset: c.value.start, len: c.value.len().max(1), location: None });
            found += 1;
            if found >= max_results { Err(Stop::Limit(c.value.start + 1)) } else { Ok(()) }
        };
        let r = match &q.0 {
            Compiled::Json(segs) => {
                let r = v.root();
                let root = if r.child_count == 1 { v.children(&r, 0, 1).pop().map(QNode::Val).unwrap_or(QNode::Doc) } else { QNode::Doc };
                let j = Json { v, tick: &tick, root: root.clone() };
                if segs.is_empty() {
                    match &root {
                        QNode::Val(c) => emit(c),
                        QNode::Doc => each_child(v, &QNode::Doc, &mut |c| emit(c)),
                    }
                } else {
                    j.walk(&root, segs, 0, &mut emit)
                }
            }
            Compiled::Xml(steps) => Xml { v, tick: &tick }.walk(&QNode::Doc, steps, 0, &mut emit),
        };
        r
    };
    match r {
        Ok(()) | Err(Stop::Enough) => {
            progress(lim, lim);
            SearchEnd::Finished
        }
        Err(Stop::Limit(o)) => SearchEnd::Limit(o),
        Err(Stop::Cancelled) => SearchEnd::Cancelled,
    }
}

