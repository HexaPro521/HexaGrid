//! Formula lexer, parser and reference rewriting.

use crate::model::*;
use std::sync::Arc;

#[derive(Clone, PartialEq, Debug)]
pub struct Formula {
    /// Source text without the leading `=`.
    pub text: String,
    pub ast: Expr,
    /// A stored result, used when an imported formula is not supported here.
    pub cached: Option<Value>,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum RefKind {
    Cell,
    Range,
    Cols,
    Rows,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct CRef {
    pub row: u32,
    pub col: u32,
    pub abs_row: bool,
    pub abs_col: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Ref {
    pub sheet: Option<String>,
    pub kind: RefKind,
    pub a: CRef,
    pub b: CRef,
}

impl Ref {
    pub fn range(&self) -> Range {
        let mut r = Range::new(Pos::new(self.a.row, self.a.col), Pos::new(self.b.row, self.b.col));
        match self.kind {
            RefKind::Cols => {
                r.start.row = 0;
                r.end.row = MAX_ROWS - 1;
            }
            RefKind::Rows => {
                r.start.col = 0;
                r.end.col = MAX_COLS - 1;
            }
            _ => {}
        }
        r
    }

    pub fn print(&self) -> String {
        let d = |b: bool| if b { "$" } else { "" };
        let c = |r: &CRef| format!("{}{}", d(r.abs_col), col_name(r.col));
        let w = |r: &CRef| format!("{}{}", d(r.abs_row), r.row + 1);
        let body = match self.kind {
            RefKind::Cell => format!("{}{}", c(&self.a), w(&self.a)),
            RefKind::Range => format!("{}{}:{}{}", c(&self.a), w(&self.a), c(&self.b), w(&self.b)),
            RefKind::Cols => format!("{}:{}", c(&self.a), c(&self.b)),
            RefKind::Rows => format!("{}:{}", w(&self.a), w(&self.b)),
        };
        match &self.sheet {
            Some(s) => format!("{}!{}", quote_sheet(s), body),
            None => body,
        }
    }

    pub fn from_range(r: Range, sheet: Option<String>) -> Ref {
        let kind = if r.is_cell() {
            RefKind::Cell
        } else if r.full_cols() {
            RefKind::Cols
        } else if r.full_rows() {
            RefKind::Rows
        } else {
            RefKind::Range
        };
        let c = |p: Pos| CRef { row: p.row, col: p.col, abs_row: false, abs_col: false };
        Ref { sheet, kind, a: c(r.start), b: c(r.end) }
    }

    /// Shift the relative parts, as copy and paste does. `None` if it leaves the sheet.
    pub fn translate(&self, dr: i64, dc: i64) -> Option<Ref> {
        let mv = |c: CRef| {
            let use_row = self.kind != RefKind::Cols && !c.abs_row;
            let use_col = self.kind != RefKind::Rows && !c.abs_col;
            Pos::new(c.row, c.col)
                .offset(if use_row { dr } else { 0 }, if use_col { dc } else { 0 })
                .map(|p| CRef { row: p.row, col: p.col, ..c })
        };
        Some(Ref { a: mv(self.a)?, b: mv(self.b)?, ..self.clone() })
    }

    /// Replace the coordinates and keep the `$` markers.
    pub fn with_range(&self, r: Range) -> Ref {
        let mut n = self.clone();
        let full = self.range();
        let (ra, rb) = if self.a.row <= self.b.row { (r.start.row, r.end.row) } else { (r.end.row, r.start.row) };
        let (ca, cb) = if self.a.col <= self.b.col { (r.start.col, r.end.col) } else { (r.end.col, r.start.col) };
        if r != full {
            n.a.row = ra;
            n.b.row = rb;
            n.a.col = ca;
            n.b.col = cb;
        }
        n
    }
}

pub fn quote_sheet(s: &str) -> String {
    let plain = s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !s.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && parse_cell(s).is_none()
        && !s.eq_ignore_ascii_case("true")
        && !s.eq_ignore_ascii_case("false");
    if plain { s.to_string() } else { format!("'{}'", s.replace('\'', "''")) }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Cat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Expr {
    Lit(Value),
    Ref(Ref),
    Spill(Ref),
    Name(String),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Pct(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Array(Vec<Vec<Expr>>),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Tok {
    Num(f64),
    Str(String),
    Bool(bool),
    Err(ErrKind),
    Ref(Ref),
    Func(String),
    Name(String),
    Op(Op),
    Pct,
    Hash,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Unknown,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
}

/// `$B$12` → reference.
pub fn parse_cell(s: &str) -> Option<CRef> {
    let (abs_col, s) = s.strip_prefix('$').map_or((false, s), |r| (true, r));
    let n = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    let col = parse_col(&s[..n])?;
    let (row, abs_row) = parse_row(&s[n..])?;
    Some(CRef { row, col, abs_row, abs_col })
}

fn parse_row(s: &str) -> Option<(u32, bool)> {
    let (abs, s) = s.strip_prefix('$').map_or((false, s), |r| (true, r));
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let r: u32 = s.parse().ok()?;
    (r >= 1 && r <= MAX_ROWS).then(|| (r - 1, abs))
}

fn parse_colref(s: &str) -> Option<(u32, bool)> {
    let (abs, s) = s.strip_prefix('$').map_or((false, s), |r| (true, r));
    parse_col(s).map(|c| (c, abs))
}

/// Parses `A1`, `A1:B2`, `A:C`, `2:5` (no sheet).
pub fn parse_ref(s: &str) -> Option<Ref> {
    match s.split_once(':') {
        None => parse_cell(s).map(|c| Ref { sheet: None, kind: RefKind::Cell, a: c, b: c }),
        Some((l, r)) => {
            if let (Some(a), Some(b)) = (parse_cell(l), parse_cell(r)) {
                return Some(Ref { sheet: None, kind: RefKind::Range, a, b });
            }
            if let (Some((a, x)), Some((b, y))) = (parse_colref(l), parse_colref(r)) {
                let f = |col, abs_col| CRef { row: 0, col, abs_row: false, abs_col };
                return Some(Ref { sheet: None, kind: RefKind::Cols, a: f(a, x), b: f(b, y) });
            }
            if let (Some((a, x)), Some((b, y))) = (parse_row(l), parse_row(r)) {
                let f = |row, abs_row| CRef { row, col: 0, abs_row, abs_col: false };
                return Some(Ref { sheet: None, kind: RefKind::Rows, a: f(a, x), b: f(b, y) });
            }
            None
        }
    }
}

/// Parses a reference that may have a sheet prefix.
pub fn parse_full_ref(s: &str) -> Option<Ref> {
    let t = lex(s.trim().trim_start_matches('='));
    match &t[..] {
        [Token { tok: Tok::Ref(r), .. }] => Some(r.clone()),
        _ => None,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\')
}

/// Tolerant lexer: anything unrecognised becomes `Tok::Unknown`, so it also
/// works for text that is still being typed.
pub fn lex(src: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0;
    let word_end = |from: usize| {
        src[from..].char_indices().find(|(_, c)| !is_word(*c)).map_or(src.len(), |(k, _)| from + k)
    };
    // Reads a reference at `from`, including a `:` part.
    let read_ref = |from: usize| -> Option<(Ref, usize)> {
        let e = word_end(from);
        if e == from {
            return None;
        }
        if src[e..].starts_with(':') {
            let e2 = word_end(e + 1);
            if let Some(r) = parse_ref(&src[from..e2]) {
                return Some((r, e2));
            }
        }
        parse_ref(&src[from..e]).map(|r| (r, e))
    };
    while i < src.len() {
        let c = src[i..].chars().next().unwrap();
        let start = i;
        let one = i + c.len_utf8();
        let next = src[one..].chars().next();
        let (tok, end) = match c {
            c if c.is_whitespace() => {
                i = one;
                continue;
            }
            '+' => (Tok::Op(Op::Add), one),
            '-' => (Tok::Op(Op::Sub), one),
            '*' => (Tok::Op(Op::Mul), one),
            '/' => (Tok::Op(Op::Div), one),
            '^' => (Tok::Op(Op::Pow), one),
            '&' => (Tok::Op(Op::Cat), one),
            '=' => (Tok::Op(Op::Eq), one),
            '<' if next == Some('=') => (Tok::Op(Op::Le), one + 1),
            '<' if next == Some('>') => (Tok::Op(Op::Ne), one + 1),
            '<' => (Tok::Op(Op::Lt), one),
            '>' if next == Some('=') => (Tok::Op(Op::Ge), one + 1),
            '>' => (Tok::Op(Op::Gt), one),
            '%' => (Tok::Pct, one),
            '(' => (Tok::LParen, one),
            ')' => (Tok::RParen, one),
            '{' => (Tok::LBrace, one),
            '}' => (Tok::RBrace, one),
            ',' => (Tok::Comma, one),
            ';' => (Tok::Semi, one),
            '#' => match ErrKind::ALL.iter().find(|e| {
                src.get(i..i + e.text().len()).is_some_and(|s| s.eq_ignore_ascii_case(e.text()))
            }) {
                Some(e) => (Tok::Err(*e), i + e.text().len()),
                None => (Tok::Hash, one),
            },
            '"' | '\'' => {
                let mut s = String::new();
                let mut it = src[one..].char_indices().peekable();
                let mut end = None;
                while let Some((k, ch)) = it.next() {
                    if ch == c {
                        if it.peek().is_some_and(|p| p.1 == c) {
                            it.next();
                        } else {
                            end = Some(one + k + 1);
                            break;
                        }
                    }
                    s.push(ch);
                }
                match end {
                    Some(e) if c == '"' => (Tok::Str(s), e),
                    Some(e) if src[e..].starts_with('!') => match read_ref(e + 1) {
                        Some((r, e2)) if !s.contains('[') => (Tok::Ref(Ref { sheet: Some(s), ..r }), e2),
                        _ if src[e + 1..].starts_with("#REF!") => (Tok::Err(ErrKind::Ref), e + 6),
                        _ => (Tok::Unknown, word_end(e + 1)),
                    },
                    Some(e) => (Tok::Unknown, e),
                    None => (Tok::Unknown, src.len()),
                }
            }
            c if c.is_ascii_digit() || (c == '.' && next.is_some_and(|n| n.is_ascii_digit())) => {
                // `2:5` is a row range, otherwise a number.
                let w = word_end(i);
                if src[w..].starts_with(':')
                    && let Some((r, e)) = read_ref(i).filter(|r| r.0.kind == RefKind::Rows)
                {
                    (Tok::Ref(r), e)
                } else {
                    let b = src.as_bytes();
                    let mut e = i;
                    while e < b.len() && (b[e].is_ascii_digit() || b[e] == b'.') {
                        e += 1;
                    }
                    if e < b.len() && (b[e] | 32) == b'e' {
                        let mut k = e + 1;
                        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
                            k += 1;
                        }
                        if k < b.len() && b[k].is_ascii_digit() {
                            while k < b.len() && b[k].is_ascii_digit() {
                                k += 1;
                            }
                            e = k;
                        }
                    }
                    (src[i..e].parse().map_or(Tok::Unknown, Tok::Num), e)
                }
            }
            c if is_word(c) => {
                let e = word_end(i);
                let w = &src[i..e];
                if src[e..].starts_with('!') {
                    match read_ref(e + 1) {
                        Some((r, e2)) => (Tok::Ref(Ref { sheet: Some(w.to_string()), ..r }), e2),
                        None if src[e + 1..].starts_with("#REF!") => (Tok::Err(ErrKind::Ref), e + 6),
                        None => (Tok::Unknown, e + 1),
                    }
                } else if src[e..].trim_start().starts_with('(') && !w.contains('$') {
                    (Tok::Func(w.to_uppercase()), e)
                } else if let Some((r, e2)) = read_ref(i) {
                    (Tok::Ref(r), e2)
                } else if w.eq_ignore_ascii_case("true") {
                    (Tok::Bool(true), e)
                } else if w.eq_ignore_ascii_case("false") {
                    (Tok::Bool(false), e)
                } else if w.contains('$') {
                    (Tok::Unknown, e)
                } else {
                    (Tok::Name(w.to_string()), e)
                }
            }
            _ => (Tok::Unknown, one),
        };
        out.push(Token { tok, start, end });
        i = end;
    }
    out
}

struct Parser {
    toks: Vec<Token>,
    i: usize,
    depth: usize,
    len: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub msg: String,
    pub at: usize,
}

type PResult = Result<Expr, ParseError>;

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i).map(|t| &t.tok)
    }
    fn eat(&mut self, t: &Tok) -> bool {
        let hit = self.peek() == Some(t);
        self.i += hit as usize;
        hit
    }
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError { msg: msg.into(), at: self.toks.get(self.i).map_or(self.len, |t| t.start) })
    }
    fn expr(&mut self, min: u8) -> PResult {
        self.depth += 1;
        if self.depth > 200 {
            return self.err("The formula is nested too deeply.");
        }
        let mut left = self.unary()?;
        while let Some(Tok::Op(op)) = self.peek().cloned() {
            let prec = match op {
                Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => 1,
                Op::Cat => 2,
                Op::Add | Op::Sub => 3,
                Op::Mul | Op::Div => 4,
                Op::Pow => 5,
            };
            if prec < min {
                break;
            }
            self.i += 1;
            let right = self.expr(prec + 1)?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
        self.depth -= 1;
        Ok(left)
    }
    // Like Excel, unary minus binds tighter than `^`.
    fn unary(&mut self) -> PResult {
        self.depth += 1;
        if self.depth > 200 {
            return self.err("The formula is nested too deeply.");
        }
        let e = if self.eat(&Tok::Op(Op::Sub)) {
            Expr::Neg(Box::new(self.unary()?))
        } else if self.eat(&Tok::Op(Op::Add)) {
            Expr::Pos(Box::new(self.unary()?))
        } else {
            let mut e = self.primary()?;
            loop {
                if self.eat(&Tok::Pct) {
                    e = Expr::Pct(Box::new(e));
                } else if self.peek() == Some(&Tok::Hash) {
                    match e {
                        Expr::Ref(r) if r.kind == RefKind::Cell => e = Expr::Spill(r),
                        _ => return self.err("# must follow a cell reference."),
                    }
                    self.i += 1;
                } else {
                    break;
                }
            }
            e
        };
        self.depth -= 1;
        Ok(e)
    }
    fn primary(&mut self) -> PResult {
        let Some(t) = self.peek().cloned() else {
            return self.err("The formula ends too early.");
        };
        self.i += 1;
        Ok(match t {
            Tok::Num(n) => Expr::Lit(Value::Num(n)),
            Tok::Str(s) => Expr::Lit(Value::text(s)),
            Tok::Bool(b) => Expr::Lit(Value::Bool(b)),
            Tok::Err(e) => Expr::Lit(Value::Err(e)),
            Tok::Ref(r) => Expr::Ref(r),
            Tok::Name(n) => Expr::Name(n),
            Tok::LParen => {
                let e = self.expr(0)?;
                if !self.eat(&Tok::RParen) {
                    return self.err("A closing parenthesis is missing.");
                }
                e
            }
            Tok::Func(name) => {
                self.eat(&Tok::LParen);
                let mut args = vec![];
                if !self.eat(&Tok::RParen) {
                    loop {
                        if matches!(self.peek(), Some(Tok::Comma | Tok::Semi | Tok::RParen)) {
                            args.push(Expr::Lit(Value::Empty));
                        } else {
                            args.push(self.expr(0)?);
                        }
                        if self.eat(&Tok::RParen) {
                            break;
                        }
                        if !self.eat(&Tok::Comma) && !self.eat(&Tok::Semi) {
                            return self.err(format!("Expected , or ) in {name}."));
                        }
                    }
                }
                Expr::Call(name, args)
            }
            Tok::LBrace => {
                let mut rows = vec![vec![]];
                loop {
                    let e = self.unary()?;
                    rows.last_mut().unwrap().push(e);
                    if self.eat(&Tok::Comma) {
                        continue;
                    }
                    if self.eat(&Tok::Semi) {
                        rows.push(vec![]);
                        continue;
                    }
                    if self.eat(&Tok::RBrace) {
                        break;
                    }
                    return self.err("A closing brace is missing.");
                }
                if rows.iter().any(|r| r.len() != rows[0].len()) {
                    return self.err("All rows of an array need the same length.");
                }
                Expr::Array(rows)
            }
            _ => {
                self.i -= 1;
                return self.err("Something is wrong in this part of the formula.");
            }
        })
    }
}

pub fn parse(text: &str) -> PResult {
    let mut p = Parser { toks: lex(text), i: 0, depth: 0, len: text.len() };
    let e = p.expr(0)?;
    if p.i < p.toks.len() {
        return p.err("Something is wrong in this part of the formula.");
    }
    Ok(e)
}

impl Formula {
    /// Parses text (no `=`), upper-cases functions and references, and closes
    /// missing parentheses.
    pub fn new(text: &str) -> Result<Formula, ParseError> {
        let text = text.trim();
        let mut src = text.to_string();
        let ast = match parse(&src) {
            Ok(a) => a,
            Err(e) => {
                let count = |t: Tok| lex(text).iter().filter(|k| k.tok == t).count();
                let missing = count(Tok::LParen).saturating_sub(count(Tok::RParen));
                src.push_str(&")".repeat(missing));
                parse(&src).map_err(|_| e)?
            }
        };
        let text = rewrite(&src, |t| match t {
            Tok::Ref(r) => Some(r.print()),
            Tok::Func(f) => Some(f.clone()),
            Tok::Bool(b) => Some(if *b { "TRUE" } else { "FALSE" }.into()),
            _ => None,
        });
        Ok(Formula { text, ast, cached: None })
    }

    pub fn arc(text: &str) -> Result<Arc<Formula>, ParseError> {
        Formula::new(text).map(Arc::new)
    }

    /// Rewrites references. `f` returns `None` to keep one, or
    /// `Some(None)` to turn it into `#REF!`.
    pub fn map_refs(self: &Arc<Self>, mut f: impl FnMut(&Ref) -> Option<Option<Ref>>) -> Arc<Formula> {
        let mut changed = false;
        let text = rewrite(&self.text, |t| match t {
            Tok::Ref(r) => f(r).map(|n| {
                changed = true;
                n.map_or("#REF!".into(), |n| n.print())
            }),
            _ => None,
        });
        if !changed {
            return self.clone();
        }
        match Formula::new(&text) {
            Ok(mut n) => {
                n.cached = self.cached.clone();
                Arc::new(n)
            }
            Err(_) => self.clone(),
        }
    }

    pub fn translate(self: &Arc<Self>, dr: i64, dc: i64) -> Arc<Formula> {
        if dr == 0 && dc == 0 {
            return self.clone();
        }
        self.map_refs(|r| Some(r.translate(dr, dc)))
    }
}

pub fn rewrite(src: &str, mut f: impl FnMut(&Tok) -> Option<String>) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let mut last = 0;
    for t in lex(src) {
        if let Some(s) = f(&t.tok) {
            out.push_str(&src[last..t.start]);
            out.push_str(&s);
            last = t.end;
        }
    }
    out.push_str(&src[last..]);
    out
}
