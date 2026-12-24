//! Evaluation of conditional formats for display.

use crate::engine::{Engine, truth};
use crate::formula::{Expr, Formula};
use crate::model::*;
use std::collections::HashMap;

/// A rule with the statistics it needs, computed once per change.
pub struct Prepared {
    range: Range,
    rule: Rule,
    fill: Option<Rgb>,
    color: Option<Rgb>,
    bold: bool,
    lo: f64,
    hi: f64,
    limit: f64,
    counts: HashMap<String, u32>,
    ast: Option<Expr>,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Look {
    pub fill: Option<Rgb>,
    pub color: Option<Rgb>,
    pub bold: bool,
    pub bar: Option<(f32, Rgb)>,
}

pub fn prepare(wb: &Workbook, eng: &Engine, s: &Sheet) -> Vec<Prepared> {
    s.cond
        .iter()
        .map(|c| {
            let mut nums = vec![];
            let mut counts = HashMap::new();
            eng.for_each(wb, s.id, c.range, |_, v| {
                if let Value::Num(n) = v {
                    nums.push(n);
                }
                if matches!(c.rule, Rule::Duplicate | Rule::Unique) {
                    *counts.entry(v.plain().to_lowercase()).or_insert(0) += 1;
                }
            });
            nums.sort_by(f64::total_cmp);
            let at = |i: usize| nums.get(i).copied();
            let limit = match c.rule {
                Rule::Top(n) => at(nums.len().saturating_sub(n as usize)),
                Rule::Bottom(n) => at((n as usize).min(nums.len()).saturating_sub(1)),
                Rule::AboveAverage | Rule::BelowAverage => Some(nums.iter().sum::<f64>() / nums.len().max(1) as f64),
                _ => None,
            };
            Prepared {
                range: c.range,
                rule: c.rule.clone(),
                fill: c.fill,
                color: c.color,
                bold: c.bold,
                lo: at(0).unwrap_or(0.0),
                hi: nums.last().copied().unwrap_or(0.0),
                limit: limit.unwrap_or(0.0),
                counts,
                ast: match &c.rule {
                    Rule::Formula(t) => Formula::new(t).ok().map(|f| f.ast),
                    _ => None,
                },
            }
        })
        .collect()
}

/// Combined look of a cell; earlier rules win.
pub fn look(rules: &[Prepared], wb: &Workbook, eng: &Engine, id: SheetId, p: Pos, v: &Value) -> Look {
    let mut out = Look::default();
    for r in rules.iter().filter(|r| r.range.contains(p)) {
        let n = if let Value::Num(n) = v { Some(*n) } else { None };
        let is = |f: &dyn Fn(f64) -> bool| n.is_some_and(f);
        let hit = match &r.rule {
            Rule::Greater(a) => is(&|n| n > *a),
            Rule::Less(a) => is(&|n| n < *a),
            Rule::Between(a, b) => is(&|n| n >= *a && n <= *b),
            Rule::Equal(t) => !v.is_empty() && v.plain().eq_ignore_ascii_case(t),
            Rule::Contains(t) => v.plain().to_lowercase().contains(&t.to_lowercase()),
            Rule::Duplicate | Rule::Unique => {
                let k = r.counts.get(&v.plain().to_lowercase()).copied().unwrap_or(0);
                !v.is_empty() && if r.rule == Rule::Duplicate { k > 1 } else { k == 1 }
            }
            Rule::Top(_) => is(&|n| n >= r.limit),
            Rule::Bottom(_) => is(&|n| n <= r.limit),
            Rule::AboveAverage => is(&|n| n > r.limit),
            Rule::BelowAverage => is(&|n| n < r.limit),
            Rule::Formula(_) => r.ast.as_ref().is_some_and(|e| {
                let o = r.range.start;
                let shift = (p.row as i64 - o.row as i64, p.col as i64 - o.col as i64);
                match eng.eval_at(wb, id, p, shift, e) {
                    crate::engine::Val::S(v) => truth(&v).unwrap_or(false),
                    _ => false,
                }
            }),
            Rule::Scale(c) => {
                if let (Some(n), None) = (n, out.fill) {
                    let t = if r.hi > r.lo { (n - r.lo) / (r.hi - r.lo) } else { 0.5 };
                    let x = t * (c.len() - 1) as f64;
                    let i = (x.floor() as usize).min(c.len() - 2);
                    let f = x - i as f64;
                    let mix = |k: usize| (c[i][k] as f64 + (c[i + 1][k] as f64 - c[i][k] as f64) * f).round() as u8;
                    out.fill = Some([mix(0), mix(1), mix(2)]);
                }
                false
            }
            Rule::DataBar(c) => {
                if let Some(n) = n {
                    let lo = r.lo.min(0.0);
                    let t = if r.hi > lo { (n - lo) / (r.hi - lo) } else { 0.0 };
                    out.bar = out.bar.or(Some((t.clamp(0.0, 1.0) as f32, *c)));
                }
                false
            }
        };
        if hit {
            out.fill = out.fill.or(r.fill);
            out.color = out.color.or(r.color);
            out.bold |= r.bold;
        }
    }
    out
}
