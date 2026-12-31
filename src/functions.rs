//! Function table and dispatch. Element-wise functions are in `scalar`.

use crate::engine::*;
use crate::formula::Expr;
use crate::model::*;
use crate::scalar;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub struct FuncInfo {
    pub name: &'static str,
    pub args: &'static str,
    pub desc: &'static str,
    pub cat: &'static str,
    kind: u8,
    min: usize,
    max: usize,
}

pub fn all() -> &'static [FuncInfo] {
    static T: OnceLock<Vec<FuncInfo>> = OnceLock::new();
    T.get_or_init(|| {
        let mut cat = "";
        let mut out = vec![];
        for l in include_str!("funcs.txt").lines() {
            if let Some(c) = l.strip_prefix('@') {
                cat = c;
            } else if !l.starts_with('#') && !l.is_empty() {
                let p: Vec<&'static str> = l.splitn(4, '|').collect();
                let args: Vec<&str> = p[2].split(", ").filter(|a| !a.is_empty()).collect();
                out.push(FuncInfo {
                    name: p[0],
                    kind: p[1].as_bytes()[0],
                    args: p[2],
                    desc: p[3],
                    cat,
                    min: args.iter().filter(|a| !a.starts_with('[') && **a != "...").count(),
                    max: if args.contains(&"...") { usize::MAX } else { args.len() },
                });
            }
        }
        out.sort_by_key(|f| f.name);
        out
    })
}

pub fn info(name: &str) -> Option<&'static FuncInfo> {
    static M: OnceLock<HashMap<&'static str, &'static FuncInfo>> = OnceLock::new();
    M.get_or_init(|| all().iter().map(|f| (f.name, f)).collect()).get(name).copied()
}

pub fn is_volatile(name: &str) -> bool {
    info(name).is_some_and(|i| i.kind == b'v')
}

type R = Result<Val, ErrKind>;

fn n(x: f64) -> R {
    finite(x).map(Val::S)
}

pub fn call(ev: &Ev, name: &str, args: &[Expr]) -> Val {
    let Some(i) = info(name) else { return Val::err(ErrKind::Name) };
    if args.len() < i.min || args.len() > i.max {
        return Val::err(ErrKind::Value);
    }
    let raw = matches!(
        name,
        "ISNUMBER" | "ISTEXT" | "ISNONTEXT" | "ISLOGICAL" | "ISBLANK" | "ISERROR" | "ISERR" | "ISNA" | "ERROR.TYPE" | "TYPE"
    );
    if i.kind == b's' || name == "RANDBETWEEN" {
        let vals: Vec<Val> = args.iter().map(|a| ev.eval(a)).collect();
        return ev.map_n(&vals, |v| {
            if !raw && let Some(Value::Err(e)) = v.iter().find(|x| matches!(x, Value::Err(_))) {
                return Err(*e);
            }
            scalar::call(name, v)
        });
    }
    special(ev, name, args).unwrap_or_else(Val::err)
}

/// Visits numbers as aggregates do: text and logicals inside ranges are
/// ignored, direct arguments are converted.
fn each_num(ev: &Ev, v: &Val, f: &mut dyn FnMut(f64)) -> Result<(), ErrKind> {
    let mut err = None;
    match v {
        Val::S(Value::Empty) => {}
        Val::S(v) => f(num(v)?),
        Val::A(a) => {
            for v in &a.data {
                match v {
                    Value::Num(n) => f(*n),
                    Value::Err(e) => return Err(*e),
                    _ => {}
                }
            }
        }
        Val::R(s, r) => ev.eng.for_each(ev.wb, *s, *r, |_, v| match v {
            Value::Num(n) => f(n),
            Value::Err(e) => err = err.or(Some(e)),
            _ => {}
        }),
    }
    err.map_or(Ok(()), Err)
}

fn nums(ev: &Ev, vals: &[Val]) -> Result<Vec<f64>, ErrKind> {
    let mut out = vec![];
    for v in vals {
        each_num(ev, v, &mut |x| out.push(x))?;
    }
    Ok(out)
}

fn each_value(ev: &Ev, v: &Val, f: &mut dyn FnMut(&Value)) {
    match v {
        Val::S(v) => f(v),
        Val::A(a) => a.data.iter().for_each(f),
        Val::R(s, r) => ev.eng.for_each(ev.wb, *s, *r, |_, v| f(&v)),
    }
}

/// Like `Ev::array`, but keeps a single error value as an element.
fn raw_array(ev: &Ev, v: &Val) -> Arc<Array> {
    match ev.deref(v.clone()) {
        Val::A(a) => a,
        v => Arc::new(Array::new(1, 1, vec![ev.first(v)])),
    }
}

fn mean(v: &[f64]) -> Result<f64, ErrKind> {
    if v.is_empty() { Err(ErrKind::Div0) } else { Ok(v.iter().sum::<f64>() / v.len() as f64) }
}

fn variance(v: &[f64], sample: bool) -> Result<f64, ErrKind> {
    let k = v.len() as f64 - sample as u8 as f64;
    if k <= 0.0 {
        return Err(ErrKind::Div0);
    }
    let m = mean(v)?;
    Ok(v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / k)
}

fn percentile(v: &mut [f64], k: f64, exclusive: bool) -> Result<f64, ErrKind> {
    let len = v.len() as f64;
    if v.is_empty() || !(0.0..=1.0).contains(&k) {
        return Err(ErrKind::Num);
    }
    v.sort_by(f64::total_cmp);
    let at = if exclusive { k * (len + 1.0) - 1.0 } else { k * (len - 1.0) };
    if at < 0.0 || at > len - 1.0 {
        return Err(ErrKind::Num);
    }
    let lo = at.floor() as usize;
    let hi = (lo + 1).min(v.len() - 1);
    Ok(v[lo] + (v[hi] - v[lo]) * (at - lo as f64))
}

fn mode(v: &[f64]) -> Result<f64, ErrKind> {
    let mut count: HashMap<u64, usize> = HashMap::new();
    for x in v {
        *count.entry(x.to_bits()).or_default() += 1;
    }
    let best = count.values().copied().max().unwrap_or(0);
    if best < 2 {
        return Err(ErrKind::NA);
    }
    Ok(*v.iter().find(|x| count[&x.to_bits()] == best).unwrap())
}

/// `*` and `?` wildcards with `~` as escape; both sides must be lower case.
pub fn wildcard(p: &[char], t: &[char]) -> bool {
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        let esc = p.get(i) == Some(&'~') && matches!(p.get(i + 1), Some('*' | '?' | '~'));
        if esc && p[i + 1] == t[j] {
            i += 2;
            j += 1;
        } else if !esc && p.get(i) == Some(&'*') {
            star = Some((i, j));
            i += 1;
        } else if !esc && (p.get(i) == Some(&'?') || p.get(i) == Some(&t[j])) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

pub fn lower(s: &str) -> Vec<char> {
    s.to_lowercase().chars().collect()
}

enum Crit {
    Cmp(&'static str, Value),
    Pattern(Vec<char>, bool),
    Blank(bool),
}

impl Crit {
    fn new(v: &Value) -> Crit {
        let Value::Text(t) = v else {
            return Crit::Cmp("=", if v.is_empty() { Value::Num(0.0) } else { v.clone() });
        };
        let (op, rest) = ["<=", ">=", "<>", "<", ">", "="]
            .into_iter()
            .find_map(|o| t.strip_prefix(o).map(|r| (o, r)))
            .unwrap_or(("", t));
        if rest.is_empty() && matches!(op, "=" | "<>" | "") {
            return Crit::Blank(op != "<>");
        }
        let val = crate::numfmt::parse_input(rest).0;
        match (&val, op) {
            (Value::Text(s), "=" | "" | "<>") => Crit::Pattern(lower(s), op != "<>"),
            (_, "") => Crit::Cmp("=", val),
            _ => Crit::Cmp(op, val),
        }
    }
    fn test(&self, v: &Value) -> bool {
        match self {
            Crit::Blank(want) => (v.is_empty() || matches!(v, Value::Text(t) if t.is_empty())) == *want,
            Crit::Pattern(p, want) => matches!(v, Value::Text(t) if wildcard(p, &lower(t))) == *want,
            Crit::Cmp(op, c) => {
                let conv;
                let v = match (v, c) {
                    // Numbers stored as text count as equal numbers.
                    (Value::Text(t), Value::Num(_)) if matches!(*op, "=" | "<>") => {
                        conv = crate::numfmt::parse_input(t).0;
                        &conv
                    }
                    _ => v,
                };
                if std::mem::discriminant(v) != std::mem::discriminant(c) {
                    return *op == "<>";
                }
                let o = compare(v, c);
                match *op {
                    "=" => o.is_eq(),
                    "<>" => o.is_ne(),
                    "<" => o.is_lt(),
                    ">" => o.is_gt(),
                    "<=" => o.is_le(),
                    _ => o.is_ge(),
                }
            }
        }
    }
}

/// Flat indexes selected by range/criteria pairs, with the range size.
fn matching(ev: &Ev, pairs: &[Val]) -> Result<(Vec<usize>, usize, usize), ErrKind> {
    let mut mask: Vec<bool> = vec![];
    let mut dims = None;
    for p in pairs.chunks(2) {
        let [range, crit] = p else { return Err(ErrKind::Value) };
        let c = Crit::new(&ev.first(crit.clone()));
        let a = raw_array(ev, range);
        match dims {
            None => {
                dims = Some((a.rows, a.cols));
                mask = a.data.iter().map(|v| c.test(v)).collect();
            }
            Some(d) if d != (a.rows, a.cols) => return Err(ErrKind::Value),
            _ => mask.iter_mut().zip(&a.data).for_each(|(m, v)| *m = *m && c.test(v)),
        }
    }
    let (r, c) = dims.ok_or(ErrKind::Value)?;
    Ok((mask.iter().enumerate().filter(|x| *x.1).map(|x| x.0).collect(), r, c))
}

fn picked(ev: &Ev, target: &Val, pairs: &[Val]) -> Result<Vec<f64>, ErrKind> {
    let (idx, rows, cols) = matching(ev, pairs)?;
    // The target takes its size from the criteria range.
    let target = match target {
        Val::R(s, r) => {
            let e = r.start.offset(rows as i64 - 1, cols as i64 - 1).ok_or(ErrKind::Ref)?;
            Val::R(*s, Range::new(r.start, e))
        }
        v => v.clone(),
    };
    let a = raw_array(ev, &target);
    let mut out = vec![];
    for i in idx {
        match a.data.get(i) {
            Some(Value::Num(n)) => out.push(*n),
            Some(Value::Err(e)) => return Err(*e),
            None => return Err(ErrKind::Value),
            _ => {}
        }
    }
    Ok(out)
}

fn aggregate(k: usize, v: &mut [f64], filled: usize) -> Result<f64, ErrKind> {
    Ok(match k {
        1 => mean(v)?,
        2 => v.len() as f64,
        3 => filled as f64,
        4..=6 if v.is_empty() => 0.0,
        4 => v.iter().copied().fold(f64::MIN, f64::max),
        5 => v.iter().copied().fold(f64::MAX, f64::min),
        6 => v.iter().product(),
        7 => variance(v, true)?.sqrt(),
        8 => variance(v, false)?.sqrt(),
        9 => v.iter().sum(),
        10 => variance(v, true)?,
        11 => variance(v, false)?,
        12 => percentile(v, 0.5, false)?,
        13 => mode(v)?,
        _ => return Err(ErrKind::Value),
    })
}

/// Position in a list. `mode`: 0 exact, -1 next smaller, 1 next larger, 2 wildcard.
fn find(list: &[Value], key: &Value, mode: i32, last_first: bool) -> Option<usize> {
    let same = |v: &Value| std::mem::discriminant(v) == std::mem::discriminant(key);
    let pat = match key {
        Value::Text(t) if mode == 2 && t.contains(['*', '?', '~']) => Some(lower(t)),
        _ => None,
    };
    let hit = |v: &Value| match (&pat, v) {
        (Some(p), Value::Text(t)) => wildcard(p, &lower(t)),
        _ => same(v) && compare(v, key).is_eq(),
    };
    let exact = if last_first { list.iter().rposition(hit) } else { list.iter().position(hit) };
    if exact.is_some() || mode == 0 || mode == 2 {
        return exact;
    }
    let want = if mode < 0 { Ordering::Less } else { Ordering::Greater };
    let mut best: Option<usize> = None;
    for (i, v) in list.iter().enumerate().filter(|(_, v)| same(v)) {
        if compare(v, key) == want && best.is_none_or(|b| compare(v, &list[b]) == want.reverse()) {
            best = Some(i);
        }
    }
    best
}

/// Last entry that is not greater than the key, for ascending data.
fn find_sorted(list: &[Value], key: &Value) -> Option<usize> {
    let same = |v: &Value| std::mem::discriminant(v) == std::mem::discriminant(key);
    let mut best = None;
    for (i, v) in list.iter().enumerate().filter(|(_, v)| same(v)) {
        if compare(v, key).is_gt() {
            break;
        }
        best = Some(i);
    }
    best
}

fn lookup_key(v: Value) -> Result<Value, ErrKind> {
    match v {
        Value::Err(e) => Err(e),
        Value::Empty => Ok(Value::Num(0.0)),
        v => Ok(v),
    }
}

/// Runs `f` for every element when the lookup value is an array.
fn lift(ev: &Ev, key: Val, f: impl Fn(Value) -> R) -> R {
    match ev.deref(key) {
        Val::A(a) => {
            let d = a.data.iter().map(|k| f(k.clone()).map_or_else(Value::Err, |v| ev.first(v))).collect();
            Ok(Val::arr(a.rows, a.cols, d))
        }
        v => f(ev.first(v)),
    }
}

fn select(a: &Array, rows: &[usize], cols: &[usize]) -> Val {
    let d = rows.iter().flat_map(|r| cols.iter().map(move |c| a.get(*r, *c).clone())).collect();
    Val::arr(rows.len(), cols.len(), d)
}

fn all_idx(k: usize) -> Vec<usize> {
    (0..k).collect()
}

/// One row, one column or one cell of a value. Ranges stay ranges.
fn part(ev: &Ev, v: &Val, r: Option<usize>, c: Option<usize>) -> R {
    if let Val::R(s, rg) = v {
        if r.is_some_and(|r| r as u64 >= rg.rows() as u64) || c.is_some_and(|c| c as u64 >= rg.cols() as u64) {
            return Err(ErrKind::Ref);
        }
        let mut o = *rg;
        if let Some(r) = r {
            o.start.row = rg.start.row + r as u32;
            o.end.row = o.start.row;
        }
        if let Some(c) = c {
            o.start.col = rg.start.col + c as u32;
            o.end.col = o.start.col;
        }
        return Ok(Val::R(*s, o));
    }
    let a = ev.array(v.clone())?;
    if r.is_some_and(|r| r >= a.rows) || c.is_some_and(|c| c >= a.cols) {
        return Err(ErrKind::Ref);
    }
    let rows = r.map_or(all_idx(a.rows), |r| vec![r]);
    let cols = c.map_or(all_idx(a.cols), |c| vec![c]);
    Ok(select(&a, &rows, &cols))
}

fn flip(v: Val, yes: bool) -> Val {
    match v {
        Val::A(a) if yes => {
            let t = a.transpose();
            Val::arr(t.rows, t.cols, t.data)
        }
        v => v,
    }
}

fn pairs_xy(ev: &Ev, a: Val, b: Val) -> Result<(Vec<f64>, Vec<f64>), ErrKind> {
    let (a, b) = (ev.array(a)?, ev.array(b)?);
    if a.data.len() != b.data.len() {
        return Err(ErrKind::NA);
    }
    let mut out = (vec![], vec![]);
    for p in a.data.iter().zip(&b.data) {
        match p {
            (Value::Num(x), Value::Num(y)) => {
                out.0.push(*x);
                out.1.push(*y);
            }
            (Value::Err(e), _) | (_, Value::Err(e)) => return Err(*e),
            _ => {}
        }
    }
    Ok(out)
}

/// (sum of xy deviations, of x squared, of y squared, mean x, mean y)
fn moments(x: &[f64], y: &[f64]) -> Result<(f64, f64, f64, f64, f64), ErrKind> {
    let (mx, my) = (mean(x)?, mean(y)?);
    let mut s = (0.0, 0.0, 0.0);
    for (a, b) in x.iter().zip(y) {
        s.0 += (a - mx) * (b - my);
        s.1 += (a - mx).powi(2);
        s.2 += (b - my).powi(2);
    }
    Ok((s.0, s.1, s.2, mx, my))
}

fn matrix(ev: &Ev, v: Val) -> Result<Vec<Vec<f64>>, ErrKind> {
    let a = ev.array(v)?;
    (0..a.rows)
        .map(|r| a.row(r).iter().map(|v| if let Value::Num(n) = v { Ok(*n) } else { Err(ErrKind::Value) }).collect())
        .collect()
}

/// Gauss-Jordan elimination: determinant and inverse.
fn invert(mut m: Vec<Vec<f64>>) -> Result<(f64, Vec<Vec<f64>>), ErrKind> {
    let k = m.len();
    if m.iter().any(|r| r.len() != k) {
        return Err(ErrKind::Value);
    }
    let mut inv: Vec<Vec<f64>> = (0..k).map(|i| (0..k).map(|j| (i == j) as u8 as f64).collect()).collect();
    let mut det = 1.0;
    for i in 0..k {
        let p = (i..k).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs())).unwrap();
        if m[p][i].abs() < 1e-14 {
            return Ok((0.0, vec![]));
        }
        if p != i {
            m.swap(p, i);
            inv.swap(p, i);
            det = -det;
        }
        let d = m[i][i];
        det *= d;
        for j in 0..k {
            m[i][j] /= d;
            inv[i][j] /= d;
        }
        for r in (0..k).filter(|r| *r != i) {
            let f = m[r][i];
            for j in 0..k {
                m[r][j] -= f * m[i][j];
                inv[r][j] -= f * inv[i][j];
            }
        }
    }
    Ok((det, inv))
}

/// Root of a present-value function: Newton first, then bisection.
fn solve_rate(f: impl Fn(f64) -> f64, guess: f64) -> Result<f64, ErrKind> {
    let mut r = guess;
    for _ in 0..100 {
        let d = (f(r + 1e-6) - f(r - 1e-6)) / 2e-6;
        let next = r - f(r) / d;
        if !next.is_finite() || next <= -1.0 {
            break;
        }
        if (next - r).abs() < 1e-12 {
            return Ok(next);
        }
        r = next;
    }
    let grid: Vec<f64> = (0..400).map(|i| -0.99 + (i as f64 / 40.0).powi(3) * 0.05).collect();
    for w in grid.windows(2) {
        let (mut a, mut b) = (w[0], w[1]);
        if f(a).is_finite() && f(b).is_finite() && f(a) * f(b) <= 0.0 {
            for _ in 0..100 {
                let m = (a + b) / 2.0;
                if f(a) * f(m) <= 0.0 { b = m } else { a = m }
            }
            return Ok((a + b) / 2.0);
        }
    }
    Err(ErrKind::Num)
}

/// Functions that decide themselves which arguments to evaluate.
fn lazy(ev: &Ev, name: &str, args: &[Expr]) -> Option<R> {
    Some(match name {
        "IF" => {
            let c = ev.eval(&args[0]);
            let c = ev.deref(c);
            let branch = |i: usize| match args.get(i) {
                Some(e) => ev.eval(e),
                None => Val::S(Value::Bool(i == 1)),
            };
            if let Val::A(_) = c {
                return Some(Ok(ev.map_n(&[c, branch(1), branch(2)], |v| {
                    Ok(if truth(&v[0])? { v[1].clone() } else { v[2].clone() })
                })));
            }
            truth(&ev.first(c)).map(|t| branch(if t { 1 } else { 2 }))
        }
        "IFS" => {
            for p in args.chunks(2) {
                if p.len() < 2 {
                    return Some(Err(ErrKind::Value));
                }
                match truth(&ev.scalar(&p[0])) {
                    Ok(true) => return Some(Ok(ev.eval(&p[1]))),
                    Ok(false) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
            Err(ErrKind::NA)
        }
        "IFERROR" | "IFNA" => {
            let bad = |v: &Value| match v {
                Value::Err(e) => name == "IFERROR" || *e == ErrKind::NA,
                _ => false,
            };
            let v = ev.eval(&args[0]);
            Ok(match ev.deref(v) {
                Val::S(v) if bad(&v) => ev.eval(&args[1]),
                Val::A(a) if a.data.iter().any(bad) => {
                    let alt = ev.eval(&args[1]);
                    ev.map_n(&[Val::A(a), alt], |v| Ok(if bad(&v[0]) { v[1].clone() } else { v[0].clone() }))
                }
                v => v,
            })
        }
        "SWITCH" => {
            let x = ev.scalar(&args[0]);
            if let Value::Err(e) = x {
                return Some(Err(e));
            }
            for p in args[1..].chunks(2) {
                match p {
                    [k, v] if compare(&ev.scalar(k), &x).is_eq() => return Some(Ok(ev.eval(v))),
                    [d] => return Some(Ok(ev.eval(d))),
                    _ => {}
                }
            }
            Err(ErrKind::NA)
        }
        "CHOOSE" => match num(&ev.scalar(&args[0])) {
            Ok(i) if i >= 1.0 && (i as usize) < args.len() => Ok(ev.eval(&args[i as usize])),
            Ok(_) => Err(ErrKind::Value),
            Err(e) => Err(e),
        },
        "LET" => {
            if args.len() % 2 == 0 {
                return Some(Err(ErrKind::Value));
            }
            let base = ev.lets.borrow().len();
            let mut res = Ok(());
            for p in args[..args.len() - 1].chunks(2) {
                let Expr::Name(nm) = &p[0] else {
                    res = Err(ErrKind::Name);
                    break;
                };
                let v = ev.eval(&p[1]);
                ev.lets.borrow_mut().push((nm.clone(), v));
            }
            let v = res.map(|_| ev.eval(&args[args.len() - 1]));
            ev.lets.borrow_mut().truncate(base);
            v
        }
        _ => return None,
    })
}

fn special(ev: &Ev, name: &str, args: &[Expr]) -> R {
    if let Some(r) = lazy(ev, name, args) {
        return r;
    }
    let v: Vec<Val> = args.iter().map(|a| ev.eval(a)).collect();
    // Scalar argument helpers; an omitted or empty argument takes the default.
    let opt = |i: usize, d: f64| -> Result<f64, ErrKind> {
        match v.get(i) {
            None | Some(Val::S(Value::Empty)) => Ok(d),
            Some(x) => num(&ev.first(x.clone())),
        }
    };
    let flag = |i: usize, d: bool| -> Result<bool, ErrKind> {
        match v.get(i) {
            None | Some(Val::S(Value::Empty)) => Ok(d),
            Some(x) => truth(&ev.first(x.clone())),
        }
    };
    let arg = |i: usize| opt(i, 0.0);
    let arr = |i: usize| ev.array(v[i].clone());

    match name {
        "SUM" => {
            let mut s = 0.0;
            for x in &v {
                each_num(ev, x, &mut |k| s += k)?;
            }
            n(s)
        }
        "SPARKLINE" => {
            let kind = v.get(1).map(|x| text(&ev.first(x.clone()))).transpose()?.unwrap_or_default();
            let kind = crate::spark::Kind::parse(&kind).ok_or(ErrKind::Value)?;
            crate::spark::letters(&crate::spark::numbers(&arr(0)?.data), kind).map(Val::S)
        }
        "RAND" => n(scalar::random()),
        "NOW" => n(crate::numfmt::now_serial()),
        "TODAY" => n(crate::numfmt::now_serial().floor()),
        "COUNT" => {
            let mut c = 0;
            for x in &v {
                let direct = matches!(x, Val::S(_));
                each_value(ev, x, &mut |v| {
                    c += (matches!(v, Value::Num(_)) || direct && num(v).is_ok() && !v.is_empty()) as usize
                });
            }
            n(c as f64)
        }
        "COUNTA" => {
            let mut c = 0;
            v.iter().for_each(|x| each_value(ev, x, &mut |v| c += !v.is_empty() as usize));
            n(c as f64)
        }
        "COUNTBLANK" => {
            let total = match &v[0] {
                Val::R(_, r) => r.count(),
                x => raw_array(ev, x).data.len() as u64,
            };
            let mut c = 0;
            each_value(ev, &v[0], &mut |v| {
                c += !(v.is_empty() || matches!(v, Value::Text(t) if t.is_empty())) as u64
            });
            n((total - c) as f64)
        }
        "AVERAGE" => n(mean(&nums(ev, &v)?)?),
        "MIN" => n(aggregate(5, &mut nums(ev, &v)?, 0)?),
        "MAX" => n(aggregate(4, &mut nums(ev, &v)?, 0)?),
        "PRODUCT" => n(aggregate(6, &mut nums(ev, &v)?, 0)?),
        "MEDIAN" => n(percentile(&mut nums(ev, &v)?, 0.5, false)?),
        "MODE" | "MODE.SNGL" => n(mode(&nums(ev, &v)?)?),
        "STDEV" | "STDEV.S" => n(variance(&nums(ev, &v)?, true)?.sqrt()),
        "STDEVP" | "STDEV.P" => n(variance(&nums(ev, &v)?, false)?.sqrt()),
        "VAR" | "VAR.S" => n(variance(&nums(ev, &v)?, true)?),
        "VARP" | "VAR.P" => n(variance(&nums(ev, &v)?, false)?),
        "SUMSQ" => n(nums(ev, &v)?.iter().map(|x| x * x).sum()),
        "AVERAGEA" => {
            let (mut s, mut c, mut err) = (0.0, 0.0, None);
            for x in &v {
                each_value(ev, x, &mut |v| match v {
                    Value::Err(e) => err = Some(*e),
                    Value::Empty => {}
                    Value::Text(_) => c += 1.0,
                    v => {
                        s += num(v).unwrap_or(0.0);
                        c += 1.0;
                    }
                });
            }
            match err {
                Some(e) => Err(e),
                None if c == 0.0 => Err(ErrKind::Div0),
                None => n(s / c),
            }
        }
        "AVEDEV" | "DEVSQ" | "GEOMEAN" | "HARMEAN" | "SKEW" | "KURT" => {
            let x = nums(ev, &v)?;
            let m = mean(&x)?;
            let k = x.len() as f64;
            match name {
                "AVEDEV" => n(x.iter().map(|a| (a - m).abs()).sum::<f64>() / k),
                "DEVSQ" => n(x.iter().map(|a| (a - m).powi(2)).sum()),
                "GEOMEAN" | "HARMEAN" if x.iter().any(|a| *a <= 0.0) => Err(ErrKind::Num),
                "GEOMEAN" => n((x.iter().map(|a| a.ln()).sum::<f64>() / k).exp()),
                "HARMEAN" => n(k / x.iter().map(|a| 1.0 / a).sum::<f64>()),
                _ => {
                    let sd = variance(&x, true)?.sqrt();
                    if sd == 0.0 || k < 3.0 || (name == "KURT" && k < 4.0) {
                        return Err(ErrKind::Div0);
                    }
                    let p = |e| x.iter().map(|a| ((a - m) / sd).powi(e)).sum::<f64>();
                    if name == "SKEW" {
                        n(k / ((k - 1.0) * (k - 2.0)) * p(3))
                    } else {
                        n(k * (k + 1.0) / ((k - 1.0) * (k - 2.0) * (k - 3.0)) * p(4)
                            - 3.0 * (k - 1.0).powi(2) / ((k - 2.0) * (k - 3.0)))
                    }
                }
            }
        }
        "LARGE" | "SMALL" => {
            let mut x = nums(ev, &v[..1])?;
            x.sort_by(f64::total_cmp);
            if name == "LARGE" {
                x.reverse();
            }
            Ok(ev.map1(v[1].clone(), |k| {
                let k = num(k)?.ceil();
                let i = if k < 1.0 { usize::MAX } else { k as usize - 1 };
                x.get(i).map(|v| Value::Num(*v)).ok_or(ErrKind::Num)
            }))
        }
        "PERCENTILE" | "PERCENTILE.INC" | "PERCENTILE.EXC" => {
            n(percentile(&mut nums(ev, &v[..1])?, arg(1)?, name.ends_with("EXC"))?)
        }
        "QUARTILE" | "QUARTILE.INC" => n(percentile(&mut nums(ev, &v[..1])?, arg(1)?.trunc() / 4.0, false)?),
        "TRIMMEAN" => {
            let mut x = nums(ev, &v[..1])?;
            x.sort_by(f64::total_cmp);
            let p = arg(1)?;
            if !(0.0..1.0).contains(&p) {
                return Err(ErrKind::Num);
            }
            let cut = (x.len() as f64 * p / 2.0).floor() as usize;
            n(mean(&x[cut..x.len() - cut])?)
        }
        "RANK" | "RANK.EQ" | "RANK.AVG" => {
            let list = nums(ev, &v[1..2])?;
            let asc = flag(2, false)?;
            Ok(ev.map1(v[0].clone(), |k| {
                let k = num(k)?;
                let ties = list.iter().filter(|x| **x == k).count();
                if ties == 0 {
                    return Err(ErrKind::NA);
                }
                let before = list.iter().filter(|x| if asc { **x < k } else { **x > k }).count();
                let avg = if name == "RANK.AVG" { (ties - 1) as f64 / 2.0 } else { 0.0 };
                Ok(Value::Num(before as f64 + 1.0 + avg))
            }))
        }
        "SUMIF" | "AVERAGEIF" => {
            let target = v.get(2).unwrap_or(&v[0]);
            // An array of criteria gives an array of results.
            lift(ev, v[1].clone(), |c| {
                let x = picked(ev, target, &[v[0].clone(), Val::S(c)])?;
                n(if name == "SUMIF" { x.iter().sum() } else { mean(&x)? })
            })
        }
        "COUNTIF" => lift(ev, v[1].clone(), |c| n(matching(ev, &[v[0].clone(), Val::S(c)])?.0.len() as f64)),
        "COUNTIFS" => n(matching(ev, &v)?.0.len() as f64),
        "SUMIFS" => n(picked(ev, &v[0], &v[1..])?.iter().sum()),
        "AVERAGEIFS" => n(mean(&picked(ev, &v[0], &v[1..])?)?),
        "MAXIFS" => n(aggregate(4, &mut picked(ev, &v[0], &v[1..])?, 0)?),
        "MINIFS" => n(aggregate(5, &mut picked(ev, &v[0], &v[1..])?, 0)?),
        "SUMPRODUCT" => {
            let a: Vec<_> = (0..v.len()).map(arr).collect::<Result<_, _>>()?;
            if a.iter().any(|x| (x.rows, x.cols) != (a[0].rows, a[0].cols)) {
                return Err(ErrKind::Value);
            }
            let mut s = 0.0;
            for i in 0..a[0].data.len() {
                let mut p = 1.0;
                for x in &a {
                    p *= match &x.data[i] {
                        Value::Num(n) => *n,
                        Value::Err(e) => return Err(*e),
                        _ => 0.0,
                    };
                }
                s += p;
            }
            n(s)
        }
        "SUMXMY2" | "SUMX2MY2" => {
            let (x, y) = pairs_xy(ev, v[0].clone(), v[1].clone())?;
            let sq = name == "SUMXMY2";
            n(x.iter().zip(&y).map(|(a, b)| if sq { (a - b).powi(2) } else { a * a - b * b }).sum())
        }
        "SUBTOTAL" | "AGGREGATE" => subtotal(ev, name == "SUBTOTAL", &v),
        "GCD" | "LCM" => {
            fn gcd(a: u64, b: u64) -> u64 {
                if b == 0 { a } else { gcd(b, a % b) }
            }
            let x = nums(ev, &v)?;
            if x.iter().any(|a| *a < 0.0 || *a > 9e15) {
                return Err(ErrKind::Num);
            }
            let mut it = x.iter().map(|a| *a as u64);
            if name == "GCD" {
                return n(it.fold(0, gcd) as f64);
            }
            let l = it.try_fold(1u64, |l, a| if a == 0 { Some(0) } else { (l / gcd(l, a)).checked_mul(a) });
            n(l.ok_or(ErrKind::Num)? as f64)
        }
        "MMULT" => {
            let (a, b) = (matrix(ev, v[0].clone())?, matrix(ev, v[1].clone())?);
            if a[0].len() != b.len() {
                return Err(ErrKind::Value);
            }
            let cols = b[0].len();
            let mut d = vec![];
            for r in &a {
                for c in 0..cols {
                    d.push(Value::Num(r.iter().zip(&b).map(|(x, y)| x * y[c]).sum()));
                }
            }
            Ok(Val::arr(a.len(), cols, d))
        }
        "MDETERM" => n(invert(matrix(ev, v[0].clone())?)?.0),
        "MINVERSE" => {
            let (d, m) = invert(matrix(ev, v[0].clone())?)?;
            if d == 0.0 {
                return Err(ErrKind::Num);
            }
            Ok(Val::arr(m.len(), m.len(), m.into_iter().flatten().map(Value::Num).collect()))
        }
        "MUNIT" => {
            let k = arg(0)?;
            if !(1.0..=2000.0).contains(&k) {
                return Err(ErrKind::Value);
            }
            let k = k as usize;
            Ok(Val::arr(k, k, (0..k * k).map(|i| Value::Num((i / k == i % k) as u8 as f64)).collect()))
        }
        "CORREL" | "PEARSON" | "RSQ" | "COVAR" | "COVARIANCE.P" | "COVARIANCE.S" | "SLOPE" | "INTERCEPT" => {
            let (y, x) = pairs_xy(ev, v[0].clone(), v[1].clone())?;
            let (sxy, sxx, syy, mx, my) = moments(&x, &y)?;
            let k = x.len() as f64;
            let div = |a: f64, b: f64| if b == 0.0 { Err(ErrKind::Div0) } else { Ok(a / b) };
            n(match name {
                "CORREL" | "PEARSON" => div(sxy, (sxx * syy).sqrt())?,
                "RSQ" => div(sxy * sxy, sxx * syy)?,
                "COVAR" | "COVARIANCE.P" => sxy / k,
                "COVARIANCE.S" => div(sxy, k - 1.0)?,
                "SLOPE" => div(sxy, sxx)?,
                _ => my - div(sxy, sxx)? * mx,
            })
        }
        "FORECAST" | "FORECAST.LINEAR" => {
            let (y, x) = pairs_xy(ev, v[1].clone(), v[2].clone())?;
            let (sxy, sxx, _, mx, my) = moments(&x, &y)?;
            if sxx == 0.0 {
                return Err(ErrKind::Div0);
            }
            Ok(ev.map1(v[0].clone(), |a| finite(my + sxy / sxx * (num(a)? - mx))))
        }
        "FREQUENCY" => {
            let data = nums(ev, &v[..1])?;
            let mut bins = nums(ev, &v[1..])?;
            bins.sort_by(f64::total_cmp);
            let mut c = vec![0.0; bins.len() + 1];
            for x in data {
                c[bins.iter().position(|b| x <= *b).unwrap_or(bins.len())] += 1.0;
            }
            Ok(Val::arr(c.len(), 1, c.into_iter().map(Value::Num).collect()))
        }
        "AND" | "OR" | "XOR" => {
            let (mut t, mut f, mut err) = (0, 0, None);
            for x in &v {
                let direct = matches!(x, Val::S(_));
                each_value(ev, x, &mut |v| match truth(v) {
                    _ if v.is_empty() => {}
                    Ok(true) => t += 1,
                    Ok(false) => f += 1,
                    Err(e) if direct || matches!(v, Value::Err(_)) => err = err.or(Some(e)),
                    _ => {}
                });
            }
            if let Some(e) = err {
                return Err(e);
            }
            if t + f == 0 {
                return Err(ErrKind::Value);
            }
            Ok(Val::S(Value::Bool(match name {
                "AND" => f == 0,
                "OR" => t > 0,
                _ => t % 2 == 1,
            })))
        }
        "VLOOKUP" | "HLOOKUP" => {
            let vert = name == "VLOOKUP";
            let idx = arg(2)?;
            if idx < 1.0 {
                return Err(ErrKind::Value);
            }
            let line = |i: usize| {
                let p = if vert { part(ev, &v[1], None, Some(i)) } else { part(ev, &v[1], Some(i), None) };
                p.map(|p| raw_array(ev, &p))
            };
            let (keys, res) = (line(0)?, line(idx as usize - 1)?);
            let approx = flag(3, true)?;
            lift(ev, v[0].clone(), |k| {
                let k = lookup_key(k)?;
                let hit = if approx { find_sorted(&keys.data, &k) } else { find(&keys.data, &k, 2, false) };
                hit.map(|i| Val::S(res.data[i].clone())).ok_or(ErrKind::NA)
            })
        }
        "LOOKUP" => {
            let a = raw_array(ev, &v[1]);
            let line = |r, c| part(ev, &v[1], r, c).map(|p| raw_array(ev, &p));
            let (keys, res) = if v.len() > 2 {
                (a, raw_array(ev, &v[2]))
            } else if a.rows >= a.cols {
                (line(None, Some(0))?, line(None, Some(a.cols - 1))?)
            } else {
                (line(Some(0), None)?, line(Some(a.rows - 1), None)?)
            };
            lift(ev, v[0].clone(), |k| {
                let i = find_sorted(&keys.data, &lookup_key(k)?).ok_or(ErrKind::NA)?;
                res.data.get(i).cloned().map(Val::S).ok_or(ErrKind::NA)
            })
        }
        "MATCH" | "XMATCH" => {
            let list = raw_array(ev, &v[1]);
            if list.rows > 1 && list.cols > 1 {
                return Err(ErrKind::NA);
            }
            let x = name == "XMATCH";
            let mode = opt(2, if x { 0.0 } else { 1.0 })? as i32;
            let last = x && opt(3, 1.0)? < 0.0;
            lift(ev, v[0].clone(), |k| {
                let k = lookup_key(k)?;
                let hit = match (x, mode) {
                    (true, m) => find(&list.data, &k, m, last),
                    (false, 0) => find(&list.data, &k, 2, false),
                    (false, 1..) => find_sorted(&list.data, &k),
                    (false, _) => find(&list.data, &k, 1, false),
                };
                hit.map(|i| Val::S(Value::Num(i as f64 + 1.0))).ok_or(ErrKind::NA)
            })
        }
        "XLOOKUP" => {
            let keys = raw_array(ev, &v[1]);
            let vert = keys.cols == 1;
            let mode = opt(4, 0.0)? as i32;
            let last = opt(5, 1.0)? < 0.0;
            lift(ev, v[0].clone(), |k| match find(&keys.data, &lookup_key(k)?, mode, last) {
                Some(i) if vert => part(ev, &v[2], Some(i), None),
                Some(i) => part(ev, &v[2], None, Some(i)),
                None => match v.get(3) {
                    Some(d) if !matches!(d, Val::S(Value::Empty)) => Ok(d.clone()),
                    _ => Err(ErrKind::NA),
                },
            })
        }
        "INDEX" => {
            let (rows, cols) = match &v[0] {
                Val::R(_, r) => (r.rows(), r.cols()),
                x => {
                    let a = ev.array(x.clone())?;
                    (a.rows as u32, a.cols as u32)
                }
            };
            let (mut r, mut c) = (arg(1)?, arg(2)?);
            if v.len() == 2 && rows == 1 && cols > 1 {
                (r, c) = (1.0, r);
            }
            if r < 0.0 || c < 0.0 {
                return Err(ErrKind::Value);
            }
            // Zero selects a whole row or column.
            let ix = |x: f64, len: u32| match x as usize {
                0 if len == 1 => Some(0),
                0 => None,
                x => Some(x - 1),
            };
            part(ev, &v[0], ix(r, rows), ix(c, cols))
        }
        "OFFSET" => {
            let Val::R(s, r) = &v[0] else { return Err(ErrKind::Value) };
            let h = opt(3, r.rows() as f64)? as i64;
            let w = opt(4, r.cols() as f64)? as i64;
            if h < 1 || w < 1 {
                return Err(ErrKind::Ref);
            }
            let a = r.start.offset(arg(1)?.floor() as i64, arg(2)?.floor() as i64).ok_or(ErrKind::Ref)?;
            let b = a.offset(h - 1, w - 1).ok_or(ErrKind::Ref)?;
            Ok(Val::R(*s, Range::new(a, b)))
        }
        "INDIRECT" => {
            let t = text(&ev.first(v[0].clone()))?;
            if let Some(r) = crate::formula::parse_full_ref(&t) {
                let (s, r) = ev.resolve(&r)?;
                return Ok(Val::R(s, r));
            }
            if ev.wb.names.contains_key(&t.to_uppercase()) { Ok(ev.eval(&Expr::Name(t))) } else { Err(ErrKind::Ref) }
        }
        "ROW" | "COLUMN" => {
            let r = match v.first() {
                None => Range::cell(ev.pos),
                Some(Val::R(_, r)) => ev.eng.clip(*r),
                _ => return Err(ErrKind::Value),
            };
            let list = |a: u32, z: u32| (a..=z).map(|x| Value::Num(x as f64 + 1.0)).collect::<Vec<_>>();
            Ok(if name == "ROW" {
                Val::arr(r.rows() as usize, 1, list(r.start.row, r.end.row))
            } else {
                Val::arr(1, r.cols() as usize, list(r.start.col, r.end.col))
            })
        }
        "ROWS" | "COLUMNS" => {
            let (r, c) = match &v[0] {
                Val::R(_, r) => (r.rows() as f64, r.cols() as f64),
                x => {
                    let a = ev.array(x.clone())?;
                    (a.rows as f64, a.cols as f64)
                }
            };
            n(if name == "ROWS" { r } else { c })
        }
        "TRANSPOSE" => Ok(flip(Val::A(raw_array(ev, &v[0])), true)),
        "FORMULATEXT" | "ISFORMULA" => {
            let Val::R(s, r) = &v[0] else { return Err(ErrKind::Value) };
            match (name, ev.wb.sheet(*s).ok_or(ErrKind::Ref)?.content(r.start)) {
                ("ISFORMULA", c) => Ok(Val::S(Value::Bool(matches!(c, Content::Formula(_))))),
                (_, Content::Formula(f)) => Ok(Val::S(Value::text(format!("={}", f.text)))),
                _ => Err(ErrKind::NA),
            }
        }
        "ISREF" => Ok(Val::S(Value::Bool(matches!(v[0], Val::R(..))))),
        "SHEET" | "SHEETS" => {
            let id = match v.first() {
                Some(Val::R(s, _)) => *s,
                _ => ev.sheet,
            };
            let i = ev.wb.sheets.iter().position(|s| s.id == id).ok_or(ErrKind::Ref)?;
            n(if name == "SHEET" { i + 1 } else { ev.wb.sheets.len() } as f64)
        }
        "FILTER" => {
            let (a, m) = (raw_array(ev, &v[0]), arr(1)?);
            let mut idx = vec![];
            for (i, x) in m.data.iter().enumerate() {
                if truth(x)? {
                    idx.push(i);
                }
            }
            let by_row = m.cols == 1 && m.rows == a.rows;
            if !by_row && !(m.rows == 1 && m.cols == a.cols) {
                return Err(ErrKind::Value);
            }
            if idx.is_empty() {
                return v.get(2).cloned().ok_or(ErrKind::Calc);
            }
            Ok(if by_row { select(&a, &idx, &all_idx(a.cols)) } else { select(&a, &all_idx(a.rows), &idx) })
        }
        "SORT" | "SORTBY" => {
            let by_col = name == "SORT" && flag(3, false)?;
            let mut a = (*raw_array(ev, &v[0])).clone();
            if by_col {
                a = a.transpose();
            }
            let mut keys: Vec<(Vec<Value>, bool)> = vec![];
            if name == "SORT" {
                let i = opt(1, 1.0)?;
                if i < 1.0 || i as usize > a.cols {
                    return Err(ErrKind::Value);
                }
                keys.push(((0..a.rows).map(|r| a.get(r, i as usize - 1).clone()).collect(), opt(2, 1.0)? < 0.0));
            } else {
                for i in (1..v.len()).step_by(2) {
                    let k = raw_array(ev, &v[i]);
                    if k.data.len() != a.rows {
                        return Err(ErrKind::Value);
                    }
                    keys.push((k.data.clone(), opt(i + 1, 1.0)? < 0.0));
                }
            }
            let mut idx = all_idx(a.rows);
            idx.sort_by(|x, y| {
                keys.iter().map(|(k, d)| sort_order(&k[*x], &k[*y], *d)).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
            });
            Ok(flip(select(&a, &idx, &all_idx(a.cols)), by_col))
        }
        "UNIQUE" => {
            let by_col = flag(1, false)?;
            let once = flag(2, false)?;
            let a = raw_array(ev, &v[0]);
            let a = if by_col { a.transpose() } else { (*a).clone() };
            let key = |r: usize| -> Vec<(u8, String)> {
                let kind = |v: &Value| match v {
                    Value::Empty => 0,
                    Value::Num(_) => 1,
                    Value::Text(_) => 2,
                    Value::Bool(_) => 3,
                    Value::Err(_) => 4,
                };
                a.row(r).iter().map(|v| (kind(v), v.plain().to_lowercase())).collect()
            };
            let keys: Vec<_> = (0..a.rows).map(key).collect();
            let mut count = HashMap::new();
            keys.iter().for_each(|k| *count.entry(k).or_insert(0) += 1);
            let mut seen = std::collections::HashSet::new();
            let idx: Vec<usize> =
                (0..a.rows).filter(|r| if once { count[&keys[*r]] == 1 } else { seen.insert(&keys[*r]) }).collect();
            Ok(flip(select(&a, &idx, &all_idx(a.cols)), by_col))
        }
        "SEQUENCE" | "RANDARRAY" => {
            let (r, c) = (opt(0, 1.0)?, opt(1, 1.0)?);
            if r < 1.0 || c < 1.0 || r * c > 4_000_000.0 {
                return Err(ErrKind::Value);
            }
            let (r, c) = (r as usize, c as usize);
            let data = if name == "SEQUENCE" {
                let (s, d) = (opt(2, 1.0)?, opt(3, 1.0)?);
                (0..r * c).map(|i| Value::Num(s + d * i as f64)).collect()
            } else {
                let (lo, hi, int) = (opt(2, 0.0)?, opt(3, 1.0)?, flag(4, false)?);
                let one = |_| {
                    let x = scalar::random();
                    Value::Num(if int { (lo + x * (hi - lo + 1.0)).floor() } else { lo + x * (hi - lo) })
                };
                (0..r * c).map(one).collect()
            };
            Ok(Val::arr(r, c, data))
        }
        "TAKE" | "DROP" => {
            let a = raw_array(ev, &v[0]);
            let take = name == "TAKE";
            let span = |len: usize, i: usize| -> Result<Vec<usize>, ErrKind> {
                let k = opt(i, if take { len as f64 } else { 0.0 })?.trunc();
                let m = (k.abs() as usize).min(len);
                Ok(match (take, k < 0.0) {
                    (true, false) => (0..m).collect(),
                    (true, true) => (len - m..len).collect(),
                    (false, false) => (m..len).collect(),
                    (false, true) => (0..len - m).collect(),
                })
            };
            Ok(select(&a, &span(a.rows, 1)?, &span(a.cols, 2)?))
        }
        "CHOOSECOLS" | "CHOOSEROWS" => {
            let a = raw_array(ev, &v[0]);
            let cols = name == "CHOOSECOLS";
            let len = if cols { a.cols } else { a.rows } as f64;
            let mut idx = vec![];
            for k in nums(ev, &v[1..])? {
                let i = if k < 0.0 { len + k } else { k - 1.0 };
                if k == 0.0 || i < 0.0 || i >= len {
                    return Err(ErrKind::Value);
                }
                idx.push(i as usize);
            }
            Ok(if cols { select(&a, &all_idx(a.rows), &idx) } else { select(&a, &idx, &all_idx(a.cols)) })
        }
        "VSTACK" | "HSTACK" => {
            let vert = name == "VSTACK";
            let parts: Vec<Array> = v
                .iter()
                .map(|x| {
                    let a = raw_array(ev, x);
                    if vert { (*a).clone() } else { a.transpose() }
                })
                .collect();
            let w = parts.iter().map(|p| p.cols).max().unwrap();
            let mut d = vec![];
            for p in &parts {
                for r in 0..p.rows {
                    d.extend((0..w).map(|c| if c < p.cols { p.get(r, c).clone() } else { Value::Err(ErrKind::NA) }));
                }
            }
            Ok(flip(Val::arr(d.len() / w, w, d), !vert))
        }
        "TOCOL" | "TOROW" => {
            let ig = arg(1)? as i32;
            let skip = |v: &Value| ig & 1 != 0 && v.is_empty() || ig & 2 != 0 && matches!(v, Value::Err(_));
            let d: Vec<Value> = raw_array(ev, &v[0]).data.iter().filter(|v| !skip(v)).cloned().collect();
            let k = d.len();
            Ok(if name == "TOCOL" { Val::arr(k, 1, d) } else { Val::arr(1, k, d) })
        }
        "CONCAT" | "CONCATENATE" | "TEXTJOIN" => {
            let join = name == "TEXTJOIN";
            let delim = if join { text(&ev.first(v[0].clone()))? } else { String::new() };
            let skip = join && flag(1, true)?;
            let mut out: Vec<String> = vec![];
            for x in &v[if join { 2 } else { 0 }..] {
                for q in &raw_array(ev, x).data {
                    let t = text(q)?;
                    if !(skip && t.is_empty()) {
                        out.push(t);
                    }
                }
            }
            let s = out.join(&delim);
            if s.len() > 32_767 { Err(ErrKind::Value) } else { Ok(Val::S(Value::text(s))) }
        }
        "TEXTSPLIT" => {
            let t = text(&ev.first(v[0].clone()))?;
            let cd = text(&ev.first(v[1].clone()))?;
            let rd = v.get(2).map(|x| text(&ev.first(x.clone()))).transpose()?.unwrap_or_default();
            let split = |s: &str, d: &str| -> Vec<String> {
                if d.is_empty() { vec![s.into()] } else { s.split(d).map(String::from).collect() }
            };
            let rows: Vec<Vec<String>> = split(&t, &rd).iter().map(|l| split(l, &cd)).collect();
            let w = rows.iter().map(|r| r.len()).max().unwrap();
            let mut d = vec![];
            for r in &rows {
                d.extend((0..w).map(|i| r.get(i).map_or(Value::Err(ErrKind::NA), Value::text)));
            }
            Ok(Val::arr(rows.len(), w, d))
        }
        "NETWORKDAYS" | "WORKDAY" => {
            let free: Vec<i64> = nums(ev, &v[2..])?.iter().map(|x| *x as i64).collect();
            // Serial 2 is a Monday in the Excel calendar.
            let works = |d: i64| (d - 2).rem_euclid(7) < 5 && !free.contains(&d);
            let (a, b) = (arg(0)?.floor() as i64, arg(1)?.trunc() as i64);
            if a < 0 || b.abs() > 3_000_000 {
                return Err(ErrKind::Num);
            }
            if name == "NETWORKDAYS" {
                let c = (a.min(b)..=a.max(b)).filter(|d| works(*d)).count() as f64;
                return n(if a <= b { c } else { -c });
            }
            let (mut d, mut left) = (a, b.abs());
            while left > 0 {
                d += b.signum();
                left -= works(d) as i64;
            }
            if d < 0 { Err(ErrKind::Num) } else { n(d as f64) }
        }
        "NPV" => {
            let r = arg(0)?;
            n(nums(ev, &v[1..])?.iter().enumerate().map(|(i, x)| x / (1.0 + r).powi(i as i32 + 1)).sum())
        }
        "IRR" => {
            let x = nums(ev, &v[..1])?;
            if !x.iter().any(|a| *a > 0.0) || !x.iter().any(|a| *a < 0.0) {
                return Err(ErrKind::Num);
            }
            let f = |r: f64| x.iter().enumerate().map(|(i, a)| a / (1.0 + r).powi(i as i32)).sum::<f64>();
            n(solve_rate(f, opt(1, 0.1)?)?)
        }
        "XNPV" | "XIRR" => {
            let k = (name == "XNPV") as usize;
            let (x, d) = (nums(ev, &v[k..k + 1])?, nums(ev, &v[k + 1..k + 2])?);
            if x.len() != d.len() || x.is_empty() {
                return Err(ErrKind::Num);
            }
            let f = |r: f64| x.iter().zip(&d).map(|(a, t)| a / (1.0 + r).powf((t - d[0]) / 365.0)).sum::<f64>();
            n(if k == 1 { f(arg(0)?) } else { solve_rate(f, opt(2, 0.1)?)? })
        }
        _ => Err(ErrKind::Name),
    }
}

fn subtotal(ev: &Ev, sub: bool, v: &[Val]) -> R {
    let arg = |i: usize| v.get(i).map_or(Ok(0.0), |x| num(&ev.first(x.clone())));
    let k = arg(0)? as usize;
    let opts = if sub { 0 } else { arg(1)? as usize };
    let refs = &v[if sub { 1 } else { 2 }..];
    let skip_hidden = if sub { k > 100 } else { matches!(opts, 1 | 3 | 5 | 7) };
    let skip_err = !sub && matches!(opts, 2 | 3 | 6 | 7);
    let k = if sub && k > 100 { k - 100 } else { k };
    if sub && k > 11 {
        return Err(ErrKind::Value);
    }
    if !sub && k >= 14 {
        // LARGE, SMALL, PERCENTILE.INC and QUARTILE.INC with a trailing k.
        let mut x: Vec<f64> = vec![];
        for q in &raw_array(ev, &refs[0]).data {
            match q {
                Value::Num(n) => x.push(*n),
                Value::Err(e) if !skip_err => return Err(*e),
                _ => {}
            }
        }
        x.sort_by(f64::total_cmp);
        let p = arg(3)?;
        let at = |i: f64| if i >= 1.0 { x.get(i as usize - 1).copied().ok_or(ErrKind::Num) } else { Err(ErrKind::Num) };
        return match k {
            14 => n(at(x.len() as f64 - p + 1.0)?),
            15 => n(at(p)?),
            16 => n(percentile(&mut x, p, false)?),
            17 => n(percentile(&mut x, p / 4.0, false)?),
            _ => Err(ErrKind::Value),
        };
    }
    let (mut x, mut filled, mut err) = (vec![], 0, None);
    for r in refs {
        let Val::R(s, r) = r else { return Err(ErrKind::Value) };
        let sheet = ev.wb.sheet(*s).ok_or(ErrKind::Ref)?;
        ev.eng.for_each(ev.wb, *s, *r, |p, val| {
            if sheet.filtered_rows.contains(&p.row) && (sub || skip_hidden)
                || skip_hidden && sheet.hidden_rows.contains(&p.row)
            {
                return;
            }
            // Nested subtotals are not counted twice.
            if let Content::Formula(f) = sheet.content(p)
                && matches!(&f.ast, Expr::Call(n, _) if n == "SUBTOTAL" || n == "AGGREGATE")
            {
                return;
            }
            match val {
                Value::Num(n) => {
                    x.push(n);
                    filled += 1;
                }
                Value::Err(e) if !skip_err => err = err.or(Some(e)),
                Value::Err(_) | Value::Empty => {}
                _ => filled += 1,
            }
        });
    }
    match err {
        Some(e) if k != 2 && k != 3 => Err(e),
        _ => n(aggregate(k, &mut x, filled)?),
    }
}

/// Sort order with empty cells always last.
pub fn sort_order(a: &Value, b: &Value, desc: bool) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ if desc => compare(b, a),
        _ => compare(a, b),
    }
}
