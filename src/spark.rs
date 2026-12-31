//! Tiny charts inside a cell: `=SPARKLINE(A1:F1, "column")`.

use crate::engine::{Engine, Val};
use crate::formula::{Expr, Formula};
use crate::model::{Content, ErrKind, Pos, Sheet, Value, Workbook};

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    Line,
    Column,
    /// Only whether each is above or below zero.
    WinLoss,
}
impl Kind {
    pub fn parse(t: &str) -> Option<Kind> {
        Some(match t.trim().to_lowercase().as_str() {
            "" | "line" => Kind::Line,
            "column" | "bar" => Kind::Column,
            "winloss" => Kind::WinLoss,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Line => "line",
            Kind::Column => "column",
            Kind::WinLoss => "winloss",
        }
    }
}

/// More would be too fine to see.
const MOST: usize = 1000;

pub fn numbers<'a>(all: impl IntoIterator<Item = &'a Value>) -> Vec<f64> {
    all.into_iter().filter_map(|v| if let Value::Num(n) = v { Some(*n) } else { None }).filter(|n| n.is_finite()).take(MOST).collect()
}
/// Lowest and highest place, from 0 to 1, of each number. Columns start at zero.
pub fn places(n: &[f64], kind: Kind) -> Vec<(f32, f32)> {
    let zero = if kind == Kind::Line { None } else { Some(0.0) };
    let n: Vec<f64> = n.iter().map(|v| if kind == Kind::WinLoss { if *v == 0.0 { 0.0 } else { v.signum() } } else { *v }).collect();
    let low = n.iter().copied().chain(zero).fold(f64::INFINITY, f64::min);
    let high = n.iter().copied().chain(zero).fold(f64::NEG_INFINITY, f64::max);
    // Halves first, so that very large numbers do not overflow.
    let at = |v: f64| if high > low { ((v / 2.0 - low / 2.0) / (high / 2.0 - low / 2.0)) as f32 } else { 0.5 };
    n.iter().map(|v| if zero.is_some() { (at(v.min(0.0)), at(v.max(0.0))) } else { (at(*v), at(*v)) }).collect()
}

/// The chart in letters, for everything that shows only text.
pub fn letters(n: &[f64], kind: Kind) -> Result<Value, ErrKind> {
    if n.is_empty() {
        return Err(ErrKind::NA);
    }
    let low = n.iter().copied().fold(f64::INFINITY, f64::min);
    let high = n.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let step = |v: f64| match kind {
        Kind::WinLoss if v > 0.0 => 7,
        Kind::WinLoss if v < 0.0 => 0,
        Kind::WinLoss => 3,
        _ if high > low => (((v / 2.0 - low / 2.0) / (high / 2.0 - low / 2.0)) * 7.0).round() as usize,
        _ => 3,
    };
    const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    Ok(Value::text(n.iter().map(|v| BLOCKS[step(*v).min(7)]).collect::<String>()))
}

/// The arguments, if the whole formula is one of these charts.
pub fn args(f: &Formula) -> Option<&[Expr]> {
    match &f.ast {
        Expr::Call(name, args) if name.eq_ignore_ascii_case("SPARKLINE") && !args.is_empty() => Some(args),
        _ => None,
    }
}
/// What the chart in a cell shows. None if there is none, or an error.
pub fn of(wb: &Workbook, eng: &Engine, s: &Sheet, p: Pos) -> Option<(Vec<f64>, Kind)> {
    let Content::Formula(f) = &s.cells.get(&p)?.content else { return None };
    let args = args(f)?;
    let get = |e: &Expr| eng.eval_at(wb, s.id, p, (0, 0), e);
    let kind = match args.get(1).map(get) {
        None => Kind::Line,
        Some(Val::S(v)) => Kind::parse(&v.plain())?,
        Some(_) => return None,
    };
    let n = match get(&args[0]) {
        Val::A(a) => numbers(&a.data),
        Val::S(v) => numbers([&v]),
        Val::R(..) => return None,
    };
    (!n.is_empty()).then_some((n, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_letters() {
        let near = |a: Vec<(f32, f32)>, b: &[(f32, f32)]| assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5), "{a:?} {b:?}");
        near(places(&[1.0, 3.0, 2.0], Kind::Line), &[(0.0, 0.0), (1.0, 1.0), (0.5, 0.5)]);
        near(places(&[4.0, 2.0], Kind::Column), &[(0.0, 1.0), (0.0, 0.5)]);
        near(places(&[-1.0, 3.0], Kind::Column), &[(0.0, 0.25), (0.25, 1.0)]);
        near(places(&[-9.0, 0.0, 2.0], Kind::WinLoss), &[(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)]);
        near(places(&[5.0, 5.0], Kind::Line), &[(0.5, 0.5); 2]);
        near(places(&[f64::MAX, f64::MIN], Kind::Line), &[(1.0, 1.0), (0.0, 0.0)]);
        assert_eq!(letters(&[0.0, 7.0, 3.0], Kind::Line).unwrap(), Value::text("▁█▄"));
        assert_eq!(letters(&[-2.0, 0.0, 5.0], Kind::WinLoss).unwrap(), Value::text("▁▄█"));
        assert!(letters(&[], Kind::Line).is_err());
    }
}
