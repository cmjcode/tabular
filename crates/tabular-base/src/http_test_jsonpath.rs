//! Mesin JSONPath (subset RFC 9535, tanpa fungsi) untuk target assertion dan
//! extract integration test.
//!
//! Grammar: root `$` (opsional); child `.name`, `['name']`, `["name"]`; indeks
//! `[n]` termasuk negatif; wildcard `.*` / `[*]`; descendant `..name`, `..*`,
//! `..[n]`; slice `[start:end:step]`; union `[0,2]`, `['a','b']`; filter
//! `[?expr]` / `[?(expr)]` dengan operand `@.path`/`$.path`, literal,
//! perbandingan `== != < <= > >=`, `&&`, `||`, `!`, kurung, dan uji keberadaan.

use serde_json::Value;

/// Galat parse JSONPath; pesan English yang menyebut posisi karakter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPathError(pub String);

impl std::fmt::Display for JsonPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Batas jumlah hasil; koleksi berhenti (terpotong) tanpa galat.
pub const MAX_MATCHES: usize = 10_000;
/// Batas kedalaman penelusuran descendant (`..`).
pub const MAX_DEPTH: usize = 128;
/// Batas kedalaman kurung/negasi di filter agar parser tidak overflow.
const MAX_EXPR_DEPTH: usize = 64;
/// Batas panjang path (karakter) agar parse dan evaluasi tetap murah.
pub const MAX_PATH_CHARS: usize = 4096;
/// Batas jumlah operator `&&`/`||` di satu path: rantai panjang membuat pohon
/// ekspresi bersarang yang menghabiskan stack saat dievaluasi atau di-drop.
const MAX_LOGIC_TERMS: usize = 256;

/// Evaluasi path RFC 9535 (subset). `$` opsional di depan.
pub fn query<'a>(root: &'a Value, path: &str) -> Result<Vec<&'a Value>, JsonPathError> {
    let segments = parse_path(path)?;
    Ok(eval_segments(root, vec![root], &segments))
}

/// Path tunggal: tanpa `*`, `..`, slice, union, atau filter.
///
/// Path yang tidak bisa di-parse dianggap tunggal bila tidak memuat karakter
/// khas query (`*`, `..`, `?`, `:`, `,`), supaya path lama tetap ditangani
/// `json_lookup` seperti sebelumnya.
pub fn is_singular(path: &str) -> bool {
    match parse_path(path) {
        Ok(segs) => segments_singular(&segs),
        Err(_) => legacy_shape(path),
    }
}

fn segments_singular(segs: &[Segment]) -> bool {
    segs.iter().all(|s| {
        !s.descendant
            && s.selectors.len() == 1
            && matches!(s.selectors[0], Selector::Name(_) | Selector::Index(_))
    })
}

/// Bentuk path lama yang masih dilayani `json_lookup` meski bukan JSONPath sah
/// (mis. `items[first]`, nama berspasi): tanpa karakter khas query dan kurung
/// siku berpasangan.
fn legacy_shape(path: &str) -> bool {
    let t = path.trim();
    if t.is_empty()
        || t.chars().count() > MAX_PATH_CHARS
        || ["*", "..", "?", ":", ",", "@", "&&", "||"]
            .iter()
            .any(|c| t.contains(c))
    {
        return false;
    }
    let mut open = false;
    for c in t.chars() {
        match c {
            '[' if open => return false,
            '[' => open = true,
            ']' if !open => return false,
            ']' => open = false,
            _ => {}
        }
    }
    !open
}

/// Hasil pemilihan target: `Ok(None)` = tidak ada kecocokan. Path tunggal
/// memberi nilai apa adanya (termasuk `null`), path lain memberi array
/// semua kecocokan. Path yang tidak sah memberi galat berposisi, kecuali
/// bentuk lama yang dilayani `legacy` (lookup lama berbasis titik).
pub fn select(
    root: &Value,
    path: &str,
    legacy: impl Fn(&Value, &str) -> Option<Value>,
) -> Result<Option<Value>, JsonPathError> {
    match parse_path(path) {
        Ok(segs) => {
            let found = eval_segments(root, vec![root], &segs);
            if segments_singular(&segs) {
                Ok(found.first().map(|v| (*v).clone()))
            } else if found.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::Array(found.into_iter().cloned().collect())))
            }
        }
        Err(_) if legacy_shape(path) => Ok(legacy(root, path)),
        Err(e) => Err(e),
    }
}

/// Periksa path tanpa data: galat hanya bila bukan JSONPath sah dan bukan
/// bentuk lama.
pub fn check(path: &str) -> Result<(), JsonPathError> {
    match parse_path(path) {
        Ok(_) => Ok(()),
        Err(_) if legacy_shape(path) => Ok(()),
        Err(e) => Err(e),
    }
}

// ─── Model ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Segment {
    descendant: bool,
    selectors: Vec<Selector>,
}

#[derive(Debug, Clone)]
enum Selector {
    Name(String),
    Index(i64),
    Wildcard,
    Slice(Option<i64>, Option<i64>, i64),
    Filter(Expr),
}

#[derive(Debug, Clone)]
enum Expr {
    Or(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cmp(Operand, CmpOp, Operand),
    Exists(SubQuery),
}

#[derive(Debug, Clone)]
enum Operand {
    Lit(Value),
    Query(SubQuery),
}

#[derive(Debug, Clone)]
struct SubQuery {
    /// `true` = relatif terhadap `@`, `false` = terhadap `$`.
    relative: bool,
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

// ─── Parser ─────────────────────────────────────────────────────────────────

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    /// Jumlah operator `&&`/`||` yang sudah dibaca.
    terms: usize,
}

fn parse_path(path: &str) -> Result<Vec<Segment>, JsonPathError> {
    let path = path.trim();
    if path.chars().count() > MAX_PATH_CHARS {
        return Err(JsonPathError(format!(
            "Invalid JSONPath at position {}: the path is longer than {MAX_PATH_CHARS} characters",
            MAX_PATH_CHARS + 1
        )));
    }
    let mut p = Parser {
        chars: path.chars().collect(),
        pos: 0,
        depth: 0,
        terms: 0,
    };
    if p.chars.is_empty() {
        return Err(p.error("empty path"));
    }
    let mut segments = Vec::new();
    if p.peek() == Some('$') {
        p.pos += 1;
    } else if !matches!(p.peek(), Some('.') | Some('[')) {
        // Bentuk tanpa `$`: `a.b.0` sama dengan `$.a.b.0`.
        let name = p.name()?;
        segments.push(Segment {
            descendant: false,
            selectors: vec![Selector::Name(name)],
        });
    }
    segments.extend(p.segments()?);
    if p.pos < p.chars.len() {
        return Err(p.error("unexpected character"));
    }
    Ok(segments)
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<char> {
        self.chars.get(self.pos + off).copied()
    }

    fn error(&self, what: &str) -> JsonPathError {
        JsonPathError(format!(
            "Invalid JSONPath at position {}: {what}",
            self.pos + 1
        ))
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn eat(&mut self, s: &str) -> bool {
        let n = s.chars().count();
        if self.chars.len() >= self.pos + n
            && self.chars[self.pos..self.pos + n]
                .iter()
                .copied()
                .eq(s.chars())
        {
            self.pos += n;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), JsonPathError> {
        self.skip_ws();
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected '{c}'")))
        }
    }

    /// Nama di notasi titik: berhenti di karakter struktur atau operator.
    fn name(&mut self) -> Result<String, JsonPathError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace()
                || matches!(
                    c,
                    '.' | '['
                        | ']'
                        | '('
                        | ')'
                        | ','
                        | '\''
                        | '"'
                        | '='
                        | '!'
                        | '<'
                        | '>'
                        | '&'
                        | '|'
                        | '?'
                        | '@'
                        | '$'
                        | '*'
                )
            {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.error("expected a member name"));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    /// Rangkaian segmen `.x`, `..x`, `[...]` sampai karakter lain.
    fn segments(&mut self) -> Result<Vec<Segment>, JsonPathError> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Some('.') if self.peek_at(1) == Some('.') => {
                    self.pos += 2;
                    let selectors = match self.peek() {
                        Some('*') => {
                            self.pos += 1;
                            vec![Selector::Wildcard]
                        }
                        Some('[') => self.bracket()?,
                        _ => vec![Selector::Name(self.name()?)],
                    };
                    out.push(Segment {
                        descendant: true,
                        selectors,
                    });
                }
                Some('.') => {
                    self.pos += 1;
                    let selectors = if self.peek() == Some('*') {
                        self.pos += 1;
                        vec![Selector::Wildcard]
                    } else {
                        vec![Selector::Name(self.name()?)]
                    };
                    out.push(Segment {
                        descendant: false,
                        selectors,
                    });
                }
                Some('[') => {
                    let selectors = self.bracket()?;
                    out.push(Segment {
                        descendant: false,
                        selectors,
                    });
                }
                _ => return Ok(out),
            }
        }
    }

    /// `[sel, sel, ...]`.
    fn bracket(&mut self) -> Result<Vec<Selector>, JsonPathError> {
        self.expect('[')?;
        let mut selectors = Vec::new();
        loop {
            self.skip_ws();
            selectors.push(self.selector()?);
            self.skip_ws();
            match self.peek() {
                Some(',') => self.pos += 1,
                Some(']') => {
                    self.pos += 1;
                    return Ok(selectors);
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn selector(&mut self) -> Result<Selector, JsonPathError> {
        match self.peek() {
            Some('\'') | Some('"') => Ok(Selector::Name(self.string()?)),
            Some('*') => {
                self.pos += 1;
                Ok(Selector::Wildcard)
            }
            Some('?') => {
                self.pos += 1;
                Ok(Selector::Filter(self.or_expr()?))
            }
            Some(c) if c == '-' || c == ':' || c.is_ascii_digit() => self.index_or_slice(),
            _ => Err(self.error("expected a selector")),
        }
    }

    fn int(&mut self) -> Result<Option<i64>, JsonPathError> {
        self.skip_ws();
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return Ok(None);
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<i64>().map(Some).map_err(|_| {
            JsonPathError(format!(
                "Invalid JSONPath at position {}: bad integer",
                start + 1
            ))
        })
    }

    fn index_or_slice(&mut self) -> Result<Selector, JsonPathError> {
        let start = self.int()?;
        self.skip_ws();
        if self.peek() != Some(':') {
            return start
                .map(Selector::Index)
                .ok_or_else(|| self.error("expected an index"));
        }
        self.pos += 1;
        let end = self.int()?;
        self.skip_ws();
        let mut step = 1;
        if self.peek() == Some(':') {
            self.pos += 1;
            if let Some(s) = self.int()? {
                if s == 0 {
                    return Err(self.error("slice step must not be 0"));
                }
                step = s;
            }
        }
        Ok(Selector::Slice(start, end, step))
    }

    fn string(&mut self) -> Result<String, JsonPathError> {
        let quote = self.peek().ok_or_else(|| self.error("expected a string"))?;
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.error("unterminated string")),
                Some(c) if c == quote => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some('\\') => {
                    self.pos += 1;
                    let c = self
                        .peek()
                        .ok_or_else(|| self.error("unterminated string"))?;
                    self.pos += 1;
                    out.push(match c {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        other => other,
                    });
                }
                Some(c) => {
                    self.pos += 1;
                    out.push(c);
                }
            }
        }
    }

    fn enter(&mut self) -> Result<(), JsonPathError> {
        self.depth += 1;
        if self.depth > MAX_EXPR_DEPTH {
            Err(self.error("filter nesting too deep"))
        } else {
            Ok(())
        }
    }

    /// Hitung satu operator logika; tolak rantai yang terlalu panjang.
    fn term(&mut self) -> Result<(), JsonPathError> {
        self.terms += 1;
        if self.terms > MAX_LOGIC_TERMS {
            Err(self.error("too many && / || terms in the filter"))
        } else {
            Ok(())
        }
    }

    fn or_expr(&mut self) -> Result<Expr, JsonPathError> {
        self.enter()?;
        let mut left = self.and_expr()?;
        loop {
            self.skip_ws();
            if self.eat("||") {
                self.term()?;
                let right = self.and_expr()?;
                left = Expr::Or(Box::new(left), Box::new(right));
            } else {
                self.depth -= 1;
                return Ok(left);
            }
        }
    }

    fn and_expr(&mut self) -> Result<Expr, JsonPathError> {
        let mut left = self.unary()?;
        loop {
            self.skip_ws();
            if self.eat("&&") {
                self.term()?;
                let right = self.unary()?;
                left = Expr::And(Box::new(left), Box::new(right));
            } else {
                return Ok(left);
            }
        }
    }

    fn unary(&mut self) -> Result<Expr, JsonPathError> {
        self.skip_ws();
        if self.peek() == Some('!') && self.peek_at(1) != Some('=') {
            self.pos += 1;
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            return Ok(Expr::Not(Box::new(inner)));
        }
        if self.peek() == Some('(') {
            self.pos += 1;
            let inner = self.or_expr()?;
            self.expect(')')?;
            return Ok(inner);
        }
        let left = self.operand()?;
        self.skip_ws();
        let op = if self.eat("==") {
            Some(CmpOp::Eq)
        } else if self.eat("!=") {
            Some(CmpOp::Ne)
        } else if self.eat("<=") {
            Some(CmpOp::Le)
        } else if self.eat(">=") {
            Some(CmpOp::Ge)
        } else if self.eat("<") {
            Some(CmpOp::Lt)
        } else if self.eat(">") {
            Some(CmpOp::Gt)
        } else {
            None
        };
        match (op, left) {
            (Some(op), left) => {
                self.skip_ws();
                let right = self.operand()?;
                Ok(Expr::Cmp(left, op, right))
            }
            (None, Operand::Query(q)) => Ok(Expr::Exists(q)),
            (None, Operand::Lit(_)) => Err(self.error("a literal needs a comparison")),
        }
    }

    fn operand(&mut self) -> Result<Operand, JsonPathError> {
        self.skip_ws();
        match self.peek() {
            Some('@') | Some('$') => {
                let relative = self.peek() == Some('@');
                self.pos += 1;
                let segments = self.segments()?;
                Ok(Operand::Query(SubQuery { relative, segments }))
            }
            Some('\'') | Some('"') => Ok(Operand::Lit(Value::String(self.string()?))),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            _ => {
                for (word, value) in [
                    ("true", Value::Bool(true)),
                    ("false", Value::Bool(false)),
                    ("null", Value::Null),
                ] {
                    if self.eat(word) {
                        return Ok(Operand::Lit(value));
                    }
                }
                Err(self.error("expected a value or a query"))
            }
        }
    }

    fn number(&mut self) -> Result<Operand, JsonPathError> {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
        {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        serde_json::from_str::<serde_json::Number>(&text)
            .map(|n| Operand::Lit(Value::Number(n)))
            .map_err(|_| {
                JsonPathError(format!(
                    "Invalid JSONPath at position {}: bad number",
                    start + 1
                ))
            })
    }
}

// ─── Evaluasi ───────────────────────────────────────────────────────────────

fn eval_segments<'a>(
    root: &'a Value,
    start: Vec<&'a Value>,
    segments: &[Segment],
) -> Vec<&'a Value> {
    let mut nodes = start;
    for seg in segments {
        let mut next = Vec::new();
        for node in nodes {
            if next.len() >= MAX_MATCHES {
                break;
            }
            if seg.descendant {
                descend(root, node, seg, 0, &mut next);
            } else {
                apply_selectors(root, node, &seg.selectors, &mut next);
            }
        }
        next.truncate(MAX_MATCHES);
        nodes = next;
    }
    nodes
}

/// Terapkan selector pada `node` lalu turun ke anak-anaknya (pre-order).
fn descend<'a>(
    root: &'a Value,
    node: &'a Value,
    seg: &Segment,
    depth: usize,
    out: &mut Vec<&'a Value>,
) {
    if out.len() >= MAX_MATCHES {
        return;
    }
    apply_selectors(root, node, &seg.selectors, out);
    if depth >= MAX_DEPTH {
        return;
    }
    let children: Box<dyn Iterator<Item = &'a Value>> = match node {
        Value::Array(a) => Box::new(a.iter()),
        Value::Object(o) => Box::new(o.values()),
        _ => return,
    };
    for child in children {
        if out.len() >= MAX_MATCHES {
            return;
        }
        descend(root, child, seg, depth + 1, out);
    }
}

fn push<'a>(out: &mut Vec<&'a Value>, v: &'a Value) {
    if out.len() < MAX_MATCHES {
        out.push(v);
    }
}

fn apply_selectors<'a>(
    root: &'a Value,
    node: &'a Value,
    selectors: &[Selector],
    out: &mut Vec<&'a Value>,
) {
    for sel in selectors {
        match sel {
            Selector::Name(name) => match node {
                Value::Object(o) => {
                    if let Some(v) = o.get(name) {
                        push(out, v);
                    }
                }
                // Toleran: `a.0` pada array berarti indeks 0 (gaya json_lookup).
                Value::Array(a) => {
                    if let Some(v) = name.parse::<usize>().ok().and_then(|i| a.get(i)) {
                        push(out, v);
                    }
                }
                _ => {}
            },
            Selector::Index(i) => {
                if let Value::Array(a) = node {
                    let len = a.len() as i64;
                    let idx = if *i < 0 { len + i } else { *i };
                    if (0..len).contains(&idx) {
                        push(out, &a[idx as usize]);
                    }
                }
            }
            Selector::Wildcard => match node {
                Value::Array(a) => a.iter().for_each(|v| push(out, v)),
                Value::Object(o) => o.values().for_each(|v| push(out, v)),
                _ => {}
            },
            Selector::Slice(start, end, step) => {
                if let Value::Array(a) = node {
                    for i in slice_indices(a.len(), *start, *end, *step) {
                        push(out, &a[i]);
                    }
                }
            }
            Selector::Filter(expr) => {
                let children: Box<dyn Iterator<Item = &'a Value>> = match node {
                    Value::Array(a) => Box::new(a.iter()),
                    Value::Object(o) => Box::new(o.values()),
                    _ => continue,
                };
                for child in children {
                    if out.len() >= MAX_MATCHES {
                        break;
                    }
                    if eval_expr(root, child, expr) {
                        push(out, child);
                    }
                }
            }
        }
    }
}

/// Indeks slice dengan semantik RFC 9535 (sama seperti Python).
fn slice_indices(len: usize, start: Option<i64>, end: Option<i64>, step: i64) -> Vec<usize> {
    let n = len as i64;
    let norm = |i: i64| if i < 0 { n + i } else { i };
    let mut out = Vec::new();
    if step > 0 {
        let lower = norm(start.unwrap_or(0)).clamp(0, n);
        let upper = norm(end.unwrap_or(n)).clamp(0, n);
        let mut i = lower;
        while i < upper {
            out.push(i as usize);
            // Langkah raksasa (mis. i64::MAX) tidak boleh overflow.
            match i.checked_add(step) {
                Some(next) => i = next,
                None => break,
            }
        }
    } else {
        let upper = norm(start.unwrap_or(n - 1)).clamp(-1, n - 1);
        let lower = end.map(norm).unwrap_or(-1).clamp(-1, n - 1);
        let mut i = upper;
        while lower < i {
            out.push(i as usize);
            match i.checked_add(step) {
                Some(next) => i = next,
                None => break,
            }
        }
    }
    out
}

fn eval_expr(root: &Value, current: &Value, expr: &Expr) -> bool {
    match expr {
        Expr::Or(a, b) => eval_expr(root, current, a) || eval_expr(root, current, b),
        Expr::And(a, b) => eval_expr(root, current, a) && eval_expr(root, current, b),
        Expr::Not(e) => !eval_expr(root, current, e),
        Expr::Exists(q) => !run_sub(root, current, q).is_empty(),
        Expr::Cmp(l, op, r) => {
            let lv = operand_value(root, current, l);
            let rv = operand_value(root, current, r);
            compare(lv.as_ref(), *op, rv.as_ref())
        }
    }
}

fn run_sub<'a>(root: &'a Value, current: &'a Value, q: &SubQuery) -> Vec<&'a Value> {
    let start = if q.relative { current } else { root };
    eval_segments(root, vec![start], &q.segments)
}

/// Nilai operand; `None` = "Nothing" (query tanpa tepat satu hasil).
fn operand_value(root: &Value, current: &Value, op: &Operand) -> Option<Value> {
    match op {
        Operand::Lit(v) => Some(v.clone()),
        Operand::Query(q) => {
            let found = run_sub(root, current, q);
            (found.len() == 1).then(|| found[0].clone())
        }
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

fn less_than(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => x < y,
            _ => false,
        },
        (Value::String(x), Value::String(y)) => x < y,
        _ => false,
    }
}

fn compare(a: Option<&Value>, op: CmpOp, b: Option<&Value>) -> bool {
    let eq = match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => values_equal(x, y),
        _ => false,
    };
    let lt = |x: Option<&Value>, y: Option<&Value>| match (x, y) {
        (Some(x), Some(y)) => less_than(x, y),
        _ => false,
    };
    match op {
        CmpOp::Eq => eq,
        CmpOp::Ne => !eq,
        CmpOp::Lt => lt(a, b),
        CmpOp::Le => lt(a, b) || eq,
        CmpOp::Gt => lt(b, a),
        CmpOp::Ge => lt(b, a) || eq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"store":{"book":[
            {"t":"A","p":8.95,"isbn":"1"},
            {"t":"B","p":12.99},
            {"t":"C","p":8.99,"isbn":"3"},
            {"t":"D","p":22.99}
        ],"bike":{"p":19.95}}})
    }

    fn texts(root: &Value, path: &str) -> Vec<String> {
        query(root, path)
            .unwrap_or_else(|e| panic!("{path}: {e:?}"))
            .into_iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string())
            })
            .collect()
    }

    #[test]
    fn wildcard_and_descendant() {
        let f = fixture();
        assert_eq!(texts(&f, "$.store.book[*].t"), ["A", "B", "C", "D"]);
        assert_eq!(query(&f, "$..p").unwrap().len(), 5);
        assert_eq!(query(&f, "$.store.*").unwrap().len(), 2);
    }

    #[test]
    fn slices_unions_negative() {
        let f = fixture();
        assert_eq!(texts(&f, "$.store.book[-1].t"), ["D"]);
        assert_eq!(texts(&f, "$.store.book[0:2].t"), ["A", "B"]);
        assert_eq!(texts(&f, "$.store.book[::2].t"), ["A", "C"]);
        assert_eq!(texts(&f, "$.store.book[0,3].t"), ["A", "D"]);
        assert_eq!(texts(&f, "$['store']['bike']['p']"), ["19.95"]);
        assert_eq!(texts(&f, "$.store.book[::-1].t"), ["D", "C", "B", "A"]);
    }

    #[test]
    fn filters() {
        let f = fixture();
        assert_eq!(texts(&f, "$.store.book[?(@.p < 10)].t"), ["A", "C"]);
        assert_eq!(texts(&f, "$.store.book[?@.isbn].t"), ["A", "C"]);
        assert_eq!(texts(&f, "$.store.book[?@.p > 10 && @.t != 'D'].t"), ["B"]);
        assert_eq!(texts(&f, "$.store.book[?!(@.p < 10)].t"), ["B", "D"]);
        assert_eq!(
            texts(&f, "$.store.book[?@.t == \"B\" || @.isbn == '3'].t"),
            ["B", "C"]
        );
    }

    #[test]
    fn errors_name_the_position() {
        let f = fixture();
        let err = query(&f, "$.store.book[?(@.p <)]").unwrap_err();
        assert!(err.0.contains("position"), "{}", err.0);
        assert!(query(&f, "$.a[1:2:0]").is_err());
    }

    #[test]
    fn singular_detection() {
        assert!(is_singular("$.a.b[0]"));
        assert!(is_singular("a.b.0"));
        for p in ["$.a[*]", "$..a", "$.a[0:1]", "$.a[0,1]", "$.a[?@.x]"] {
            assert!(!is_singular(p), "{p}");
        }
    }

    #[test]
    fn huge_slice_step_does_not_overflow() {
        let v = json!({"a": [0, 1, 2, 3, 4, 5]});
        assert_eq!(texts(&v, "$.a[1:5:9223372036854775807]"), ["1"]);
        assert_eq!(texts(&v, "$.a[4:0:-9223372036854775808]"), ["4"]);
    }

    #[test]
    fn long_logic_chains_are_rejected_not_crashing() {
        let v = json!({"a": [{"x": 1}]});
        let chain = |n: usize| format!("$.a[?{}@.x]", "@.x||".repeat(n));
        assert!(query(&v, &chain(10)).is_ok());
        let err = query(&v, &chain(300)).unwrap_err();
        assert!(err.0.contains("too many"), "{}", err.0);
        let err = query(&v, &chain(100_000)).unwrap_err();
        assert!(err.0.contains("longer than"), "{}", err.0);
    }

    #[test]
    fn select_keeps_null_and_reports_bad_paths() {
        let v = json!({"items": [{"id": 1}, {"id": 2}], "a.b": 7, "n": null, "u-id": 3});
        let legacy = |_: &Value, _: &str| -> Option<Value> { None };
        assert_eq!(
            select(&v, "$.items[-1].id", legacy).unwrap(),
            Some(json!(2))
        );
        assert_eq!(select(&v, "$['a.b']", legacy).unwrap(), Some(json!(7)));
        assert_eq!(select(&v, "$.n", legacy).unwrap(), Some(Value::Null));
        assert_eq!(select(&v, "$.u-id", legacy).unwrap(), Some(json!(3)));
        assert_eq!(select(&v, "$.missing", legacy).unwrap(), None);
        assert_eq!(
            select(&v, "$.items[*].id", legacy).unwrap(),
            Some(json!([1, 2]))
        );
        let err = select(&v, "$.items[?(@.id ==", legacy).unwrap_err();
        assert!(
            err.0.starts_with("Invalid JSONPath at position"),
            "{}",
            err.0
        );
        assert!(check("$.items[?(@.id ==").is_err());
        assert!(check("$.a[").is_err());
        // Bentuk lama tetap diterima.
        assert!(check("items[first]").is_ok());
        assert!(check("$.items[0].id").is_ok());
    }

    #[test]
    fn descendant_stops_at_limits() {
        let big = Value::Array((0..20_000).map(Value::from).collect());
        assert_eq!(query(&big, "$..*").unwrap().len(), MAX_MATCHES);
        // Nilai sedalam 200 tidak menyebabkan stack overflow.
        let mut deep = json!(1);
        for _ in 0..200 {
            deep = json!({ "a": deep });
        }
        assert!(query(&deep, "$..a").unwrap().len() <= MAX_DEPTH + 1);
    }
}
