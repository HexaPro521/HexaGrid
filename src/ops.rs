//! Edits that change several cells: structure, paste, fill, sort, filter, find.

use crate::engine::Engine;
use crate::formula::{Formula, Ref, RefKind};
use crate::functions::sort_order;
use crate::model::*;
use crate::numfmt;
use imbl::{OrdMap, OrdSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Turns typed text into cell content, with a number format hint.
pub fn parse_entry(s: &str) -> Result<(Content, Option<&'static str>), String> {
    let t = s.trim_start();
    let is_formula = t.len() > 1 && t.starts_with('=')
        || t.len() > 1 && t.starts_with(['+', '-']) && numfmt::parse_input(t).0 == Value::text(s) && {
            // "+A1*2" and "-SUM(..)" are formulas; "- note" is text.
            Formula::new(t).is_ok_and(|f| !matches!(leaf(&f.ast), crate::formula::Expr::Name(_)))
        };
    if is_formula {
        let body = t.strip_prefix('=').unwrap_or(t);
        return match Formula::new(body) {
            Ok(f) => Ok((Content::Formula(Arc::new(f)), None)),
            Err(e) => Err(e.msg),
        };
    }
    let (v, f) = numfmt::parse_input(s);
    Ok((if v.is_empty() { Content::Empty } else { Content::Value(v) }, f))
}

fn leaf(e: &crate::formula::Expr) -> &crate::formula::Expr {
    use crate::formula::Expr::*;
    match e {
        Neg(a) | Pos(a) | Pct(a) => leaf(a),
        Bin(_, a, b) => match leaf(a) {
            Name(_) => leaf(a),
            _ => leaf(b),
        },
        e => e,
    }
}

/// Stores typed text. A number format hint applies to General cells only.
pub fn enter(sheet: &mut Sheet, p: Pos, text: &str) -> Result<(), String> {
    if sheet.style(p).fmt == "@" && !text.starts_with('=') {
        let c = if text.is_empty() { Content::Empty } else { Content::Value(Value::text(text)) };
        sheet.set_content(p, c);
        return Ok(());
    }
    let (c, hint) = parse_entry(text)?;
    sheet.set_content(p, c);
    let st = sheet.style(p);
    if let Some(h) = hint
        && st.fmt == "General"
    {
        let mut s = (**st).clone();
        s.fmt = h.into();
        sheet.set_style(p, Arc::new(s));
    }
    Ok(())
}

/// How a summary puts the numbers of a group together.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Total {
    Sum,
    Count,
    Average,
    Smallest,
    Largest,
}
impl Total {
    pub const ALL: [(Total, &'static str); 5] = [
        (Total::Sum, "Sum"),
        (Total::Count, "Count"),
        (Total::Average, "Average"),
        (Total::Smallest, "Smallest"),
        (Total::Largest, "Largest"),
    ];
    /// Counting takes everything that is filled in, the others take numbers.
    fn of(self, v: &[Value]) -> Value {
        if self == Total::Count {
            return Value::Num(v.iter().filter(|v| !v.is_empty()).count() as f64);
        }
        if let Some(e) = v.iter().find(|v| matches!(v, Value::Err(_))) {
            return e.clone();
        }
        let n: Vec<f64> = v.iter().filter_map(|v| if let Value::Num(n) = v { Some(*n) } else { None }).collect();
        if n.is_empty() {
            return Value::Empty;
        }
        Value::Num(match self {
            Total::Sum | Total::Count => n.iter().sum(),
            Total::Average => n.iter().sum::<f64>() / n.len() as f64,
            Total::Smallest => n.iter().copied().fold(f64::INFINITY, f64::min),
            Total::Largest => n.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        })
    }
}

/// What a summary table shows: a row for everything in `by`, inside each other, and a column for everything in
/// `across`. It stays with its sheet, so that it can be made again when the table changes.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub source: SheetId,
    pub range: Range,
    pub header: bool,
    pub by: Vec<u32>,
    pub across: Option<u32>,
    pub values: Vec<(u32, Total)>,
    /// Rows and columns it filled the last time, from A1.
    #[serde(default)]
    pub size: (u32, u32),
}

impl Summary {
    pub const MOST: usize = 4;

    /// Whether all its columns are in its table. Files can hold anything.
    pub fn valid(&self) -> bool {
        let cols = self.range.start.col..=self.range.end.col;
        let all = self.by.iter().chain(&self.across).chain(self.values.iter().map(|v| &v.0));
        !self.by.is_empty() && !self.values.is_empty() && self.range.end.col < MAX_COLS && all.into_iter().all(|c| cols.contains(c))
    }

    /// The same table after lines were added or removed in it.
    fn shifted(mut self, sh: &Shift) -> Option<Summary> {
        self.range = sh.range(self.range)?;
        if sh.axis == Axis::Col {
            self.by = self.by.iter().filter_map(|c| sh.index(*c)).collect();
            self.across = self.across.and_then(|c| sh.index(c));
            self.values = self.values.iter().filter_map(|v| Some((sh.index(v.0)?, v.1))).collect();
        }
        self.valid().then_some(self)
    }
}

/// Finds the number for the cell `change` that makes the formula in `goal` give `want`.
pub fn goal_seek(wb: &Workbook, id: SheetId, goal: Pos, want: f64, change: Pos) -> Result<f64, String> {
    let s = wb.sheet(id).ok_or("There is no such sheet.")?;
    if !matches!(s.content(goal), Content::Formula(_)) {
        return Err(format!("{} must hold a formula.", goal.name()));
    }
    if matches!(s.content(change), Content::Formula(_)) {
        return Err(format!("{} must hold a number, not a formula.", change.name()));
    }
    let first = match s.content(change) {
        Content::Value(Value::Num(n)) => *n,
        _ => 0.0,
    };
    let mut now = wb.clone();
    let mut eng = Engine::new(&now);
    // How far off the result is for a number.
    let mut off = |x: f64| -> Option<f64> {
        let mut next = now.clone();
        next.sheet_mut(id)?.set_content(change, Content::Value(Value::Num(x)));
        eng.sync(&now, &next);
        now = next;
        match eng.value(&now, id, goal) {
            Value::Num(n) if n.is_finite() => Some(n - want),
            _ => None,
        }
    };
    let close = |y: f64| y.abs() <= 1e-9 * want.abs().max(1.0);
    let none = || "No number was found that gives this result.".to_string();
    let y = off(first).ok_or_else(|| format!("{} does not give a number.", goal.name()))?;
    if close(y) {
        return Ok(first);
    }
    // Looks on both sides, farther each time, for two numbers with the result between them.
    let mut step = (first.abs() * 0.01).max(0.01);
    let (mut lo, mut hi) = ((first, y), (first, y));
    let mut pair = None;
    for _ in 0..80 {
        for (end, x) in [(&mut hi, first + step), (&mut lo, first - step)] {
            if let Some(y) = off(x) {
                if close(y) {
                    return Ok(x);
                }
                if y.signum() != end.1.signum() {
                    pair = Some((*end, (x, y)));
                    break;
                }
                *end = (x, y);
            }
        }
        if pair.is_some() {
            break;
        }
        step *= 1.6;
    }
    let (mut a, mut b) = pair.ok_or_else(none)?;
    for i in 0..200 {
        // Mostly along the straight line between the two, sometimes the middle.
        let mut x = b.0 - b.1 * (b.0 - a.0) / (b.1 - a.1);
        if i % 3 == 2 || !x.is_finite() || x <= a.0.min(b.0) || x >= a.0.max(b.0) {
            x = (a.0 + b.0) / 2.0;
        }
        if x == a.0 || x == b.0 {
            break;
        }
        let y = off(x).ok_or_else(none)?;
        if close(y) {
            // 12 rather than 11.999999999998, if that is as good.
            let round = (x * 1e6).round() / 1e6;
            return Ok(if off(round).is_some_and(close) { round } else { x });
        }
        if y.signum() == a.1.signum() { a = (x, y) } else { b = (x, y) }
    }
    let best = if a.1.abs() < b.1.abs() { a } else { b };
    // A jump over the goal is not a solution.
    if best.1.abs() <= 1e-6 * want.abs().max(1.0) { Ok(best.0) } else { Err(none()) }
}

/// Puts a summary of a table on a new sheet after it.
pub fn summarize(wb: &mut Workbook, eng: &Engine, o: &Summary) -> Result<SheetId, String> {
    let cells = summary_cells(wb, eng, o)?;
    let place = wb.sheets.iter().position(|x| x.id == o.source).map_or(0, |i| i + 1);
    let new = wb.add_sheet(place);
    let name = wb.unique_name("Summary");
    let s = wb.sheet_mut(new).unwrap();
    s.name = name;
    put_summary(s, Summary { size: (0, 0), ..o.clone() }, cells)?;
    Ok(new)
}

/// Makes the summary on a sheet again, as `o` says. Rows that were added right below the table count too.
pub fn update_summary(wb: &mut Workbook, eng: &Engine, id: SheetId, o: &Summary) -> Result<(), String> {
    let mut o = o.clone();
    let s = wb.sheet(o.source).ok_or("The table of this summary no longer exists.")?;
    let filled = |row| (o.range.start.col..=o.range.end.col).any(|c| *s.content(Pos::new(row, c)) != Content::Empty);
    while o.range.end.row + 1 < MAX_ROWS && filled(o.range.end.row + 1) {
        o.range.end.row += 1;
    }
    let cells = summary_cells(wb, eng, &o)?;
    put_summary(wb.sheet_mut(id).ok_or("The sheet no longer exists.")?, o, cells)
}

/// Makes every summary of the workbook again. Returns how many there are.
pub fn update_summaries(wb: &mut Workbook, eng: &Engine) -> Result<usize, String> {
    let all: Vec<(SheetId, Summary)> = wb.sheets.iter().filter_map(|s| Some((s.id, (**s.summary.as_ref()?).clone()))).collect();
    for (id, o) in &all {
        update_summary(wb, eng, *id, o)?;
    }
    Ok(all.len())
}

type Made = Vec<(Pos, Value, Arc<Style>)>;

fn put_summary(s: &mut Sheet, mut o: Summary, cells: Made) -> Result<(), String> {
    let size = cells.iter().fold((0, 0), |m, (p, ..)| (m.0.max(p.row + 1), m.1.max(p.col + 1)));
    let area = |(r, c): (u32, u32)| (r > 0 && c > 0).then(|| Range::new(Pos::default(), Pos::new(r - 1, c - 1)));
    // What is there now decides, whatever `o` says.
    let (was, by) = s.summary.as_ref().map_or(((0, 0), 0), |o| (o.size, o.by.len() as u32));
    let old = area(was);
    if let Some(new) = area(size) {
        let taken = s.cells_in(new).find(|(p, c)| c.content != Content::Empty && !old.is_some_and(|o| o.contains(**p)));
        if let Some((p, _)) = taken {
            return Err(format!("The summary needs the cell {}, which is not empty. Move it farther away first.", p.name()));
        }
    }
    if let Some(old) = old {
        clear(s, old, true, true);
    }
    if s.freeze == (by.min(1), by) {
        s.freeze = (1, o.by.len() as u32);
    }
    let wide = |t: &str| (t.chars().count() as f32 * 8.0 + 24.0).clamp(DEFAULT_COL_W, 320.0);
    for (p, v, st) in cells {
        let w = wide(&numfmt::format(&v, &st.fmt).text);
        if w > s.col_width(p.col) && !s.hidden_cols.contains(&p.col) {
            s.col_w.insert(p.col, w);
        }
        s.set_content(p, if v.is_empty() { Content::Empty } else { Content::Value(v) });
        s.set_style(p, st);
    }
    o.size = size;
    s.summary = Some(Arc::new(o));
    Ok(())
}

fn summary_cells(wb: &Workbook, eng: &Engine, o: &Summary) -> Result<Made, String> {
    let s = wb.sheet(o.source).ok_or("The table of this summary no longer exists.")?;
    let r = s.clip(o.range).ok_or("There is nothing in these cells.")?;
    let first = r.start.row + o.header as u32;
    if first > r.end.row {
        return Err("There are no rows to summarize.".into());
    }
    let at = |row, col| eng.value_in(wb, s, Pos::new(row, col));
    let name = |col: u32| {
        let t = if o.header { shown(wb, eng, s, Pos::new(r.start.row, col)) } else { String::new() };
        if t.is_empty() { format!("Column {}", col_name(col)) } else { t }
    };
    // The different entries of a column in order, and which of them each row has. Upper and lower case count
    // as the same, as everywhere in the app. The first spelling is shown.
    let groups = |col: u32| -> (Vec<Value>, Vec<usize>) {
        let mut seen: std::collections::HashMap<(bool, String), usize> = Default::default();
        let mut all: Vec<(Value, usize)> = vec![];
        let rows: Vec<usize> = (first..=r.end.row)
            .map(|row| {
                let v = at(row, col);
                let n = *seen.entry((matches!(v, Value::Text(_)), v.plain().to_lowercase())).or_insert(all.len());
                if n == all.len() {
                    all.push((v, n));
                }
                n
            })
            .collect();
        all.sort_by(|a, b| sort_order(&a.0, &b.0, false));
        let mut place = vec![0; all.len()];
        all.iter().enumerate().for_each(|(i, (_, n))| place[*n] = i);
        (all.into_iter().map(|v| v.0).collect(), rows.into_iter().map(|n| place[n]).collect())
    };
    let rows: Vec<_> = o.by.iter().map(|c| groups(*c)).collect();
    let cols = o.across.map(groups);
    let across = cols.as_ref().map_or(0, |c| c.0.len());
    if across * o.values.len() > 1000 {
        return Err(format!("{} has too many different entries for columns.", name(o.across.unwrap_or(0))));
    }
    // The rows of the table behind each cell. Totals need them too: an average of averages would be wrong.
    let mut cells: std::collections::HashMap<(Vec<usize>, Option<usize>), Vec<u32>> = Default::default();
    let mut lines = std::collections::BTreeSet::new();
    for (i, row) in (first..=r.end.row).enumerate() {
        let key: Vec<usize> = rows.iter().map(|g| g.1[i]).collect();
        for n in 0..=key.len() {
            for b in [cols.as_ref().map(|c| c.1[i]), None].into_iter().skip(cols.is_none() as usize) {
                cells.entry((key[..n].to_vec(), b)).or_default().push(row);
            }
        }
        lines.insert(key);
    }
    let style = |col: u32| s.style(Pos::new(first, col)).fmt.clone();
    let fmt = |f: String, bold| Arc::new(Style { fmt: f, bold, ..Style::default() });
    let label = |v: &Value| if v.is_empty() { Value::text("(empty)") } else { v.clone() };
    let title = |v: &(u32, Total)| format!("{} of {}", Total::ALL.iter().find(|t| t.0 == v.1).map_or("", |t| t.1), name(v.0));
    let one = o.values.len() == 1;

    let mut out: Made = vec![];
    for (i, c) in o.by.iter().enumerate() {
        out.push((Pos::new(0, i as u32), Value::text(name(*c)), fmt("General".into(), true)));
    }
    let labels = o.by.len() as u32;
    // Every column of numbers: the entry of `across` and the value.
    let heads: Vec<(Option<usize>, &(u32, Total))> =
        (0..across).map(Some).chain([None]).flat_map(|b| o.values.iter().map(move |v| (b, v))).collect();
    for (c, (b, v)) in heads.iter().enumerate() {
        let entry = b.map(|b| label(&cols.as_ref().unwrap().0[b]));
        let f = o.across.filter(|_| b.is_some()).map_or("General".into(), style);
        let (text, f) = match (entry, one) {
            (Some(e), true) => (e, f),
            (Some(e), false) => (Value::text(format!("{}: {}", numfmt::format(&e, &f).text, title(v))), "General".into()),
            (None, true) if o.across.is_some() => (Value::text("Total"), f),
            (None, false) if o.across.is_some() => (Value::text(format!("Total: {}", title(v))), f),
            _ => (Value::text(title(v)), f),
        };
        let mut st = (*fmt(f, true)).clone();
        st.h = HAlign::Right;
        out.push((Pos::new(0, labels + c as u32), text, Arc::new(st)));
    }
    let mut row = 0;
    let mut line = |out: &mut Made, key: &[usize], names: Vec<(u32, Value)>, total: bool| {
        row += 1;
        for (c, v) in names {
            let f = if total { "General".into() } else { style(o.by[c as usize]) };
            out.push((Pos::new(row, c), v, fmt(f, total)));
        }
        for (c, (b, (col, how))) in heads.iter().enumerate() {
            if let Some(rows) = cells.get(&(key.to_vec(), *b)) {
                let v: Vec<Value> = rows.iter().map(|r| at(*r, *col)).collect();
                let f = if *how == Total::Count { "General".into() } else { style(*col) };
                out.push((Pos::new(row, labels + c as u32), how.of(&v), fmt(f, total)));
            }
        }
    };
    let lines: Vec<Vec<usize>> = lines.into_iter().collect();
    if lines.len() as u64 * 2 >= MAX_ROWS as u64 {
        return Err("The summary would have too many rows.".into());
    }
    for (i, key) in lines.iter().enumerate() {
        // An entry is only written where it starts.
        let same = if i == 0 { 0 } else { key.iter().zip(&lines[i - 1]).take_while(|(a, b)| a == b).count() };
        let names = (same..key.len()).map(|c| (c as u32, label(&rows[c].0[key[c]]))).collect();
        line(&mut out, key, names, false);
        let same = lines.get(i + 1).map_or(0, |n| key.iter().zip(n).take_while(|(a, b)| a == b).count());
        for n in (same + 1..key.len()).rev() {
            let v = label(&rows[n - 1].0[key[n - 1]]);
            let v = numfmt::format(&v, &style(o.by[n - 1])).text;
            line(&mut out, &key[..n], vec![(n as u32 - 1, Value::text(format!("{v} total")))], true);
        }
    }
    line(&mut out, &[], vec![(0, Value::text("Total"))], true);
    Ok(out)
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum Axis {
    Row,
    Col,
}

/// Insert (`count` > 0) or delete (`count` < 0) lines at `at`.
#[derive(Copy, Clone, Debug)]
pub struct Shift {
    pub axis: Axis,
    pub at: u32,
    pub count: i64,
}

impl Shift {
    fn max(&self) -> u32 {
        if self.axis == Axis::Row { MAX_ROWS } else { MAX_COLS }
    }
    fn index(&self, i: u32) -> Option<u32> {
        if i < self.at {
            return Some(i);
        }
        if self.count < 0 && (i as i64) < self.at as i64 - self.count {
            return None;
        }
        let n = i as i64 + self.count;
        (n < self.max() as i64).then_some(n as u32)
    }
    fn span(&self, a: u32, b: u32) -> Option<(u32, u32)> {
        if a == 0 && b == self.max() - 1 {
            return Some((a, b));
        }
        if self.count > 0 {
            let a = self.index(a)?;
            return Some((a, self.index(b).unwrap_or(self.max() - 1)));
        }
        let gone_end = (self.at as i64 - self.count) as u32;
        let na = self.index(a).unwrap_or(self.at);
        let nb = match self.index(b) {
            Some(b) => b,
            None if self.at == 0 => return None,
            None => self.at - 1,
        };
        if a >= self.at && b < gone_end || na > nb { None } else { Some((na, nb)) }
    }
    pub fn pos(&self, p: Pos) -> Option<Pos> {
        Some(match self.axis {
            Axis::Row => Pos::new(self.index(p.row)?, p.col),
            Axis::Col => Pos::new(p.row, self.index(p.col)?),
        })
    }
    pub fn range(&self, r: Range) -> Option<Range> {
        Some(match self.axis {
            Axis::Row => {
                let (a, b) = self.span(r.start.row, r.end.row)?;
                Range { start: Pos::new(a, r.start.col), end: Pos::new(b, r.end.col) }
            }
            Axis::Col => {
                let (a, b) = self.span(r.start.col, r.end.col)?;
                Range { start: Pos::new(r.start.row, a), end: Pos::new(r.end.row, b) }
            }
        })
    }
    fn lines<T: Clone>(&self, m: &OrdMap<u32, T>) -> OrdMap<u32, T> {
        m.iter().filter_map(|(k, v)| Some((self.index(*k)?, v.clone()))).collect()
    }
    fn set(&self, m: &OrdSet<u32>) -> OrdSet<u32> {
        m.iter().filter_map(|k| self.index(*k)).collect()
    }
}

fn sheet_is(r: &Ref, own: &str, target: &str) -> bool {
    r.sheet.as_deref().unwrap_or(own).to_lowercase() == target.to_lowercase()
}

/// Rewrites the references of every formula in the workbook.
fn map_formulas(wb: &mut Workbook, mut f: impl FnMut(&str, &Ref) -> Option<Option<Ref>>) {
    for s in &mut wb.sheets {
        let own = s.name.clone();
        let changed: Vec<(Pos, Cell)> = s
            .cells
            .iter()
            .filter_map(|(p, c)| {
                let Content::Formula(x) = &c.content else { return None };
                let n = x.map_refs(|r| f(&own, r));
                (!Arc::ptr_eq(&n, x)).then(|| (*p, Cell { content: Content::Formula(n), style: c.style.clone() }))
            })
            .collect();
        for (p, c) in changed {
            s.cells.insert(p, c);
        }
        for c in &mut s.cond {
            if let Rule::Formula(t) = &mut c.rule
                && let Ok(x) = Formula::arc(t)
            {
                *t = x.map_refs(|r| f(&own, r)).text.clone();
            }
        }
        for v in &mut s.validations {
            if let ValidKind::ListRange(t) = &mut v.kind
                && let Ok(x) = Formula::arc(t)
            {
                *t = x.map_refs(|r| f(&own, r)).text.clone();
            }
        }
    }
    for x in wb.names.values_mut() {
        *x = x.map_refs(|r| f("", r));
    }
}

pub fn shift_lines(wb: &mut Workbook, id: SheetId, sh: Shift) -> Result<(), String> {
    let Some(s) = wb.sheet_mut(id) else { return Ok(()) };
    if sh.count > 0
        && let Some(u) = s.used()
    {
        let last = if sh.axis == Axis::Row { u.row } else { u.col };
        if last >= sh.at && last as i64 + sh.count >= sh.max() as i64 {
            return Err("There is no room: this would push cells off the end of the sheet.".into());
        }
    }
    // New lines take the format of the line before them.
    let mut cells: OrdMap<Pos, Cell> =
        s.cells.iter().filter_map(|(p, c)| Some((sh.pos(*p)?, c.clone()))).collect();
    if sh.count > 0 && sh.at > 0 {
        let prev = sh.at - 1;
        let src: Vec<(Pos, Arc<Style>)> = match sh.axis {
            Axis::Row => {
                let r = Range::new(Pos::new(prev, 0), Pos::new(prev, MAX_COLS - 1));
                s.cells_in(r).filter_map(|(p, c)| Some((*p, c.style.clone()?))).collect()
            }
            Axis::Col => {
                let r = Range::new(Pos::new(0, prev), Pos::new(MAX_ROWS - 1, prev));
                s.cells_in(r).filter_map(|(p, c)| Some((*p, c.style.clone()?))).collect()
            }
        };
        for (p, st) in src {
            for k in 1..=sh.count {
                let q = if sh.axis == Axis::Row { p.offset(k, 0) } else { p.offset(0, k) };
                if let Some(q) = q {
                    cells.insert(q, Cell { content: Content::Empty, style: Some(st.clone()) });
                }
            }
        }
    }
    s.cells = cells;
    s.notes = s.notes.iter().filter_map(|(p, n)| Some((sh.pos(*p)?, n.clone()))).collect();
    s.merges = s.merges.iter().filter_map(|m| sh.range(*m)).filter(|m| !m.is_cell()).collect();
    s.cond.retain_mut(|c| sh.range(c.range).map(|r| c.range = r).is_some());
    s.validations.retain_mut(|c| sh.range(c.range).map(|r| c.range = r).is_some());
    let frozen = |n: u32| {
        if sh.at >= n {
            n
        } else if sh.count > 0 {
            n + sh.count as u32
        } else {
            n - (-sh.count as u32).min(n - sh.at)
        }
    };
    if sh.axis == Axis::Row {
        s.row_h = sh.lines(&s.row_h);
        s.row_style = sh.lines(&s.row_style);
        s.hidden_rows = sh.set(&s.hidden_rows);
        s.filtered_rows = sh.set(&s.filtered_rows);
        s.freeze.0 = frozen(s.freeze.0);
    } else {
        s.col_w = sh.lines(&s.col_w);
        s.col_style = sh.lines(&s.col_style);
        s.hidden_cols = sh.set(&s.hidden_cols);
        s.freeze.1 = frozen(s.freeze.1);
    }
    s.filter = s.filter.take().and_then(|f| {
        let excluded = if sh.axis == Axis::Col {
            f.excluded.into_iter().filter_map(|(c, x)| Some((sh.index(c)?, x))).collect()
        } else {
            f.excluded
        };
        Some(Filter { range: sh.range(f.range)?, excluded })
    });
    if s.filter.is_none() {
        s.filtered_rows = OrdSet::new();
    }
    // Lines added or removed inside a summary make it an ordinary table.
    s.summary = s.summary.take().filter(|o| sh.at >= if sh.axis == Axis::Row { o.size.0 } else { o.size.1 });
    let name = s.name.clone();
    for s in &mut wb.sheets {
        if s.summary.as_ref().is_some_and(|o| o.source == id) {
            s.summary = s.summary.take().and_then(|o| (*o).clone().shifted(&sh)).map(Arc::new);
        }
        for c in &mut s.charts {
            c.series.retain_mut(|x| {
                if let Some((i, r)) = x.cats
                    && i == id
                {
                    x.cats = sh.range(r).map(|r| (i, r));
                }
                if let Some((i, p)) = x.name_ref
                    && i == id
                {
                    x.name_ref = sh.pos(p).map(|p| (i, p));
                }
                x.vals.0 != id || sh.range(x.vals.1).map(|r| x.vals.1 = r).is_some()
            });
        }
    }
    map_formulas(wb, |own, r| {
        if !sheet_is(r, own, &name) {
            return None;
        }
        let old = r.range();
        match sh.range(old) {
            Some(n) if n == old => None,
            Some(n) => Some(Some(r.with_range(n))),
            None => Some(None),
        }
    });
    Ok(())
}

pub fn rename_sheet(wb: &mut Workbook, id: SheetId, new: &str) {
    let Some(old) = wb.sheet(id).map(|s| s.name.clone()) else { return };
    map_formulas(wb, |_, r| match &r.sheet {
        Some(s) if s.to_lowercase() == old.to_lowercase() => {
            Some(Some(Ref { sheet: Some(new.to_string()), ..r.clone() }))
        }
        _ => None,
    });
    wb.sheet_mut(id).unwrap().name = new.to_string();
}

pub fn delete_sheet(wb: &mut Workbook, id: SheetId) {
    let Some(name) = wb.sheet(id).map(|s| s.name.to_lowercase()) else { return };
    wb.sheets.retain(|s| s.id != id);
    map_formulas(wb, |_, r| r.sheet.as_ref().is_some_and(|s| s.to_lowercase() == name).then_some(None));
    for s in &mut wb.sheets {
        s.summary = s.summary.take().filter(|o| o.source != id);
        for c in &mut s.charts {
            c.series.retain(|x| x.vals.0 != id);
            for x in &mut c.series {
                x.cats = x.cats.filter(|c| c.0 != id);
                x.name_ref = x.name_ref.filter(|c| c.0 != id);
            }
        }
    }
}

pub fn duplicate_sheet(wb: &mut Workbook, id: SheetId) -> Option<SheetId> {
    let i = wb.sheets.iter().position(|s| s.id == id)?;
    let mut s = wb.sheets[i].clone();
    s.name = wb.unique_name(&s.name);
    s.id = wb.next_id;
    wb.next_id += 1;
    let new = s.id;
    for c in &mut s.charts {
        for x in &mut c.series {
            if x.vals.0 == id {
                x.vals.0 = new;
            }
            if let Some(c) = &mut x.cats
                && c.0 == id
            {
                c.0 = new;
            }
            if let Some(c) = &mut x.name_ref
                && c.0 == id
            {
                c.0 = new;
            }
        }
    }
    wb.sheets.insert(i + 1, s);
    Some(new)
}

/// Cells copied inside the app, with formulas and formats.
#[derive(Clone, Debug)]
pub struct Clip {
    pub sheet: SheetId,
    pub range: Range,
    pub cells: Vec<(Pos, Cell)>,
    /// Calculated values in the same order as `cells`.
    pub values: Vec<Value>,
    pub merges: Vec<Range>,
    pub cut: bool,
    /// What was put on the system clipboard, to recognise our own copy.
    pub text: String,
}

/// Rows that are visible in `r`, limited to the used area.
fn visible_rows(s: &Sheet, r: Range) -> Vec<u32> {
    (r.start.row..=r.end.row).filter(|x| !s.filtered_rows.contains(x)).collect()
}

pub fn copy(wb: &Workbook, eng: &Engine, id: SheetId, range: Range, cut: bool) -> Option<Clip> {
    let s = wb.sheet(id)?;
    let r = if range.full_cols() || range.full_rows() { s.clip(range).unwrap_or(Range::cell(range.start)) } else { range };
    if r.count() > 5_000_000 {
        return None;
    }
    // A filtered selection copies only the rows that show.
    let rows = if cut { (r.start.row..=r.end.row).collect() } else { visible_rows(s, r) };
    let (mut cells, mut values, mut text) = (vec![], vec![], String::new());
    for (i, row) in rows.iter().enumerate() {
        for c in r.start.col..=r.end.col {
            let p = Pos::new(*row, c);
            let v = eng.value_in(wb, s, p);
            if c > r.start.col {
                text.push('\t');
            }
            let shown = numfmt::format(&v, &s.style(p).fmt).text;
            if shown.contains(['\t', '\n', '"']) {
                text.push_str(&format!("\"{}\"", shown.replace('"', "\"\"")));
            } else {
                text.push_str(&shown);
            }
            let st = s.style(p);
            let style = (**st != **default_style()).then(|| st.clone());
            cells.push((Pos::new(i as u32, c - r.start.col), Cell { content: s.content(p).clone(), style }));
            values.push(v);
        }
        text.push_str("\r\n");
    }
    let end = Pos::new(r.start.row + rows.len().max(1) as u32 - 1, r.end.col);
    let compact = rows.len() == r.rows() as usize;
    let merges = if compact { s.merges.iter().copied().filter(|m| r.contains_range(m)).collect() } else { vec![] };
    Some(Clip { sheet: id, range: Range { start: r.start, end }, cells, values, merges, cut, text })
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum PasteMode {
    All,
    Values,
    Formulas,
    Formats,
    Transpose,
}

/// Pastes an internal clip at `dest` and returns the filled range.
pub fn paste(wb: &mut Workbook, clip: &Clip, id: SheetId, dest: Range, mode: PasteMode) -> Result<Range, String> {
    let (h, w) = match mode {
        PasteMode::Transpose => (clip.range.cols(), clip.range.rows()),
        _ => (clip.range.rows(), clip.range.cols()),
    };
    let at = dest.start;
    // A destination that is a multiple of the source is filled repeatedly.
    let fits = |d: u32, s: u32| if !clip.cut && d > s && d % s == 0 { d / s } else { 1 };
    let (ry, rx) = (fits(dest.rows(), h), fits(dest.cols(), w));
    let end = at
        .offset((h * ry) as i64 - 1, (w * rx) as i64 - 1)
        .ok_or("The copied cells do not fit at this position.")?;
    let target = Range::new(at, end);
    if target.count() > 5_000_000 {
        return Err("The paste area is too large.".into());
    }
    if clip.cut {
        return move_cells(wb, clip, id, target);
    }
    let s = wb.sheet_mut(id).ok_or("The sheet no longer exists.")?;
    if matches!(mode, PasteMode::All) {
        s.merges.retain(|m| m.intersect(&target).is_none());
    }
    let src = clip.range.start;
    for ty in 0..ry {
        for tx in 0..rx {
            let o = Pos::new(at.row + ty * h, at.col + tx * w);
            for ((rel, c), v) in clip.cells.iter().zip(&clip.values) {
                let rel_to = if mode == PasteMode::Transpose { Pos::new(rel.col, rel.row) } else { *rel };
                let p = Pos::new(o.row + rel_to.row, o.col + rel_to.col);
                let from = Pos::new(src.row + rel.row, src.col + rel.col);
                let content = match (&c.content, mode) {
                    (Content::Formula(f), PasteMode::All | PasteMode::Formulas | PasteMode::Transpose) => {
                        let (dr, dc) = (p.row as i64 - from.row as i64, p.col as i64 - from.col as i64);
                        Content::Formula(f.translate(dr, dc))
                    }
                    (Content::Empty, PasteMode::All | PasteMode::Formulas | PasteMode::Transpose) => Content::Empty,
                    _ if v.is_empty() => Content::Empty,
                    _ => Content::Value(v.clone()),
                };
                if mode != PasteMode::Formats {
                    s.set_content(p, content);
                }
                if !matches!(mode, PasteMode::Values | PasteMode::Formulas) {
                    s.set_style(p, c.style.clone().unwrap_or(default_style().clone()));
                }
            }
            if mode == PasteMode::All {
                let (dr, dc) = (o.row as i64 - src.row as i64, o.col as i64 - src.col as i64);
                for m in &clip.merges {
                    if let (Some(a), Some(b)) = (m.start.offset(dr, dc), m.end.offset(dr, dc)) {
                        s.merges.push(Range::new(a, b));
                    }
                }
            }
        }
    }
    Ok(target)
}

/// Cut and paste: moves the current cells, and references follow them.
fn move_cells(wb: &mut Workbook, clip: &Clip, id: SheetId, target: Range) -> Result<Range, String> {
    let src = clip.range;
    let (dr, dc) =
        (target.start.row as i64 - src.start.row as i64, target.start.col as i64 - src.start.col as i64);
    let from = wb.sheet(clip.sheet).ok_or("The cut cells no longer exist.")?.name.clone();
    let to = wb.sheet(id).ok_or("The sheet no longer exists.")?.name.clone();
    let same = clip.sheet == id;
    if same && dr == 0 && dc == 0 {
        return Ok(target);
    }
    let moved = |r: Range| Range { start: r.start.offset(dr, dc).unwrap(), end: r.end.offset(dr, dc).unwrap() };
    let s = wb.sheet_mut(clip.sheet).unwrap();
    let cells: Vec<(Pos, Cell)> = s.cells_in(src).map(|(p, c)| (*p, c.clone())).collect();
    let notes: Vec<(Pos, Arc<str>)> = s.notes.iter().filter(|(p, _)| src.contains(**p)).map(|(p, n)| (*p, n.clone())).collect();
    let merges: Vec<Range> = s.merges.iter().copied().filter(|m| src.contains_range(m)).collect();
    cells.iter().for_each(|(p, _)| {
        s.cells.remove(p);
    });
    notes.iter().for_each(|(p, _)| {
        s.notes.remove(p);
    });
    s.merges.retain(|m| !src.contains_range(m));

    let d = wb.sheet_mut(id).unwrap();
    let old: Vec<Pos> = d.cells_in(target).map(|(p, _)| *p).collect();
    old.iter().for_each(|p| {
        d.cells.remove(p);
    });
    d.merges.retain(|m| m.intersect(&target).is_none());
    // Formulas that stay behind follow the moved cells.
    map_formulas(wb, |own, r| {
        let rg = r.range();
        if !sheet_is(r, own, &from) || !src.contains_range(&rg) {
            return None;
        }
        let mut n = r.with_range(moved(rg));
        if !same {
            n.sheet = Some(to.clone());
        }
        Some(Some(n))
    });
    let d = wb.sheet_mut(id).unwrap();
    for (p, mut c) in cells {
        if let Content::Formula(f) = &c.content {
            // Moved formulas keep pointing at the same cells.
            c.content = Content::Formula(f.map_refs(|r| {
                let rg = r.range();
                if sheet_is(r, &from, &from) && src.contains_range(&rg) {
                    let mut n = r.with_range(moved(rg));
                    if n.sheet.is_some() {
                        n.sheet = Some(to.clone());
                    }
                    Some(Some(n))
                } else if r.sheet.is_none() && !same {
                    Some(Some(Ref { sheet: Some(from.clone()), ..r.clone() }))
                } else {
                    None
                }
            }));
        }
        d.cells.insert(p.offset(dr, dc).unwrap(), c);
    }
    for (p, n) in notes {
        d.notes.insert(p.offset(dr, dc).unwrap(), n);
    }
    d.merges.extend(merges.into_iter().map(moved));
    for s in &mut wb.sheets {
        for x in s.charts.iter_mut().flat_map(|c| &mut c.series) {
            if x.vals.0 == clip.sheet && src.contains_range(&x.vals.1) {
                x.vals = (id, moved(x.vals.1));
            }
            if let Some((i, r)) = x.cats
                && i == clip.sheet
                && src.contains_range(&r)
            {
                x.cats = Some((id, moved(r)));
            }
            if let Some((i, p)) = x.name_ref
                && i == clip.sheet
                && src.contains(p)
            {
                x.name_ref = p.offset(dr, dc).map(|p| (id, p));
            }
        }
    }
    Ok(target)
}

/// Splits clipboard text (tab-separated, with quoted fields).
pub fn split_tsv(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![vec![String::new()]];
    let mut it = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = it.next() {
        let field = rows.last_mut().unwrap().last_mut().unwrap();
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                it.next();
                field.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if field.is_empty() && text.contains('\t') => quoted = true,
            '\t' if !quoted => rows.last_mut().unwrap().push(String::new()),
            '\r' if !quoted => {}
            '\n' if !quoted => rows.push(vec![String::new()]),
            c => field.push(c),
        }
    }
    if rows.len() > 1 && rows.last().unwrap() == &[String::new()] {
        rows.pop();
    }
    rows
}

pub fn paste_text(s: &mut Sheet, dest: Range, text: &str) -> Result<Range, String> {
    let rows = split_tsv(text);
    let w = rows.iter().map(|r| r.len()).max().unwrap_or(1);
    // One value fills the whole selection.
    if rows.len() == 1 && w == 1 && dest.count() > 1 && dest.count() <= 1_000_000 {
        for p in dest.iter() {
            enter_lenient(s, p, &rows[0][0]);
        }
        return Ok(dest);
    }
    let end = dest
        .start
        .offset(rows.len() as i64 - 1, w as i64 - 1)
        .ok_or("The copied cells do not fit at this position.")?;
    for (i, r) in rows.iter().enumerate() {
        for (j, t) in r.iter().enumerate() {
            enter_lenient(s, Pos::new(dest.start.row + i as u32, dest.start.col + j as u32), t);
        }
    }
    Ok(Range::new(dest.start, end))
}

/// Like `enter`, but keeps a broken formula as text.
pub fn enter_lenient(s: &mut Sheet, p: Pos, t: &str) {
    if enter(s, p, t).is_err() {
        s.set_content(p, Content::Value(Value::text(t)));
    }
}

pub fn clear(s: &mut Sheet, r: Range, contents: bool, formats: bool) {
    let list: Vec<Pos> = s.cells_in(r).map(|(p, _)| *p).collect();
    if formats {
        if r.full_cols() {
            (r.start.col..=r.end.col).for_each(|c| {
                s.col_style.remove(&c);
            });
        }
        if r.full_rows() {
            (r.start.row..=r.end.row).for_each(|c| {
                s.row_style.remove(&c);
            });
        }
        s.cond.retain(|c| !r.contains_range(&c.range));
        s.merges.retain(|m| m.intersect(&r).is_none());
    }
    for p in list {
        if formats {
            s.set_style(p, default_style().clone());
        }
        if contents {
            s.set_content(p, Content::Empty);
        }
    }
}

/// Changes the style of a range. Whole rows and columns store one line style.
pub fn restyle(s: &mut Sheet, r: Range, f: impl Fn(Pos, &mut Style)) {
    let apply = |st: &Arc<Style>, p: Pos| {
        let mut n = (**st).clone();
        f(p, &mut n);
        Arc::new(n)
    };
    if r.full_cols() {
        for c in r.start.col..=r.end.col {
            let st = apply(s.col_style.get(&c).unwrap_or(default_style()), Pos::new(1, c));
            s.col_style.insert(c, st);
        }
        // Row styles win over column styles, so set the crossings explicitly.
        let rows: Vec<u32> = s.row_style.keys().copied().collect();
        if r.cols() < 200 {
            for p in rows.iter().flat_map(|r2| (r.start.col..=r.end.col).map(move |c| Pos::new(*r2, c))) {
                if !s.cells.contains_key(&p) {
                    let st = apply(s.style(p), p);
                    s.set_style(p, st);
                }
            }
        } else {
            for x in rows {
                let st = apply(&s.row_style[&x].clone(), Pos::new(x, 1));
                s.row_style.insert(x, st);
            }
        }
    } else if r.full_rows() {
        for x in r.start.row..=r.end.row {
            let st = apply(s.row_style.get(&x).unwrap_or(default_style()), Pos::new(x, 1));
            s.row_style.insert(x, st);
        }
    } else {
        let mut cache: Option<(Arc<Style>, Arc<Style>)> = None;
        let uniform = r.rows() > 2 && r.cols() > 2;
        for p in r.iter() {
            let cur = s.style(p).clone();
            // Inner cells of a block share one result.
            let inner = uniform && p.row > r.start.row && p.row < r.end.row && p.col > r.start.col && p.col < r.end.col;
            let st = match &cache {
                Some((a, b)) if inner && Arc::ptr_eq(a, &cur) => b.clone(),
                _ => {
                    let b = apply(&cur, p);
                    if inner {
                        cache = Some((cur, b.clone()));
                    }
                    b
                }
            };
            s.set_style(p, st);
        }
        return;
    }
    let list: Vec<Pos> = s.cells_in(r).filter(|(_, c)| c.style.is_some()).map(|(p, _)| *p).collect();
    for p in list {
        let st = apply(s.style(p), p);
        s.set_style(p, st);
    }
}

const LISTS: [&[&str]; 4] = [
    &["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    &["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
];

/// Value number `k` of a series that continues `src` (k = src.len() is the next one).
fn series(src: &[Value], k: i64) -> Option<Value> {
    let nums: Option<Vec<f64>> = src.iter().map(|v| if let Value::Num(n) = v { Some(*n) } else { None }).collect();
    if let Some(x) = nums {
        if x.len() < 2 {
            return None;
        }
        // Least squares, which is exact for arithmetic series.
        let m = x.len() as f64;
        let (ax, ay) = ((m - 1.0) / 2.0, x.iter().sum::<f64>() / m);
        let sxy: f64 = x.iter().enumerate().map(|(i, y)| (i as f64 - ax) * (y - ay)).sum();
        let sxx: f64 = (0..x.len()).map(|i| (i as f64 - ax).powi(2)).sum();
        let v = ay + sxy / sxx * (k as f64 - ax);
        let v = (v * 1e10).round() / 1e10;
        return Some(Value::Num(v));
    }
    let Value::Text(first) = &src[0] else { return None };
    for l in LISTS {
        let at = |v: &Value| match v {
            Value::Text(t) => l.iter().position(|x| x.eq_ignore_ascii_case(t)).map(|i| i as i64),
            _ => None,
        };
        if let Some(a) = at(&src[0]) {
            let step = if src.len() > 1 { at(&src[1])? - a } else { 1 };
            return Some(Value::text(l[(a + step * k).rem_euclid(l.len() as i64) as usize]));
        }
    }
    // "Item 1", "Item 2"
    let split = |t: &str| {
        let d = t.chars().rev().take_while(|c| c.is_ascii_digit()).count();
        let (a, b) = t.split_at(t.len() - d);
        b.parse::<i64>().ok().map(|n| (a.to_string(), n, b.len()))
    };
    let (stem, a, width) = split(first)?;
    let step = match src.get(1) {
        Some(Value::Text(t)) => split(t).filter(|x| x.0 == stem)?.1 - a,
        Some(_) => return None,
        None => 1,
    };
    let n = a + step * k;
    (n >= 0).then(|| Value::text(format!("{stem}{n:0width$}")))
}

/// Extends `src` over `dst`, which contains `src` and is longer on one axis.
pub fn fill(s: &mut Sheet, src: Range, dst: Range, copy_only: bool) {
    let vertical = dst.rows() != src.rows();
    let len = if vertical { src.rows() } else { src.cols() } as i64;
    let lanes = if vertical { src.start.col..=src.end.col } else { src.start.row..=src.end.row };
    for lane in lanes {
        let at = |i: i64| {
            if vertical {
                Pos::new((src.start.row as i64 + i) as u32, lane)
            } else {
                Pos::new(lane, (src.start.col as i64 + i) as u32)
            }
        };
        let cells: Vec<(Content, Arc<Style>)> =
            (0..len).map(|i| (s.content(at(i)).clone(), s.style(at(i)).clone())).collect();
        let vals: Option<Vec<Value>> = cells
            .iter()
            .map(|c| if let Content::Value(v) = &c.0 { Some(v.clone()) } else { None })
            .collect();
        // A single date counts up; a single number is repeated.
        let single_date = match (&vals, cells.len()) {
            (Some(v), 1) if numfmt::is_date(&cells[0].1.fmt) => match v[0] {
                Value::Num(n) if n >= 1.0 => Some(n),
                _ => None,
            },
            _ => None,
        };
        let (lo, hi) = if vertical {
            (dst.start.row as i64 - src.start.row as i64, dst.end.row as i64 - src.start.row as i64)
        } else {
            (dst.start.col as i64 - src.start.col as i64, dst.end.col as i64 - src.start.col as i64)
        };
        for i in (lo..=hi).filter(|i| *i < 0 || *i >= len) {
            let j = i.rem_euclid(len);
            let (c, st) = &cells[j as usize];
            let auto = match (copy_only, single_date, &vals) {
                (true, ..) => None,
                (_, Some(n), _) => Some(Value::Num(n + i as f64)),
                (_, _, Some(v)) => series(v, i),
                _ => None,
            };
            let content = match (auto, c) {
                (Some(v), _) => Content::Value(v),
                (None, Content::Formula(f)) => {
                    let d = i - j;
                    Content::Formula(if vertical { f.translate(d, 0) } else { f.translate(0, d) })
                }
                (None, c) => c.clone(),
            };
            s.set_content(at(i), content);
            s.set_style(at(i), st.clone());
        }
    }
}

/// Sorts the rows of `r` by (column, descending) keys.
pub fn sort_rows(wb: &mut Workbook, eng: &Engine, id: SheetId, r: Range, keys: &[(u32, bool)]) -> Result<(), String> {
    let s = wb.sheet(id).ok_or("The sheet no longer exists.")?;
    let Some(r) = s.clip(r) else { return Ok(()) };
    if s.merges.iter().any(|m| m.intersect(&r).is_some()) {
        return Err("Unmerge the cells in this range before you sort it.".into());
    }
    let rows: Vec<u32> = (r.start.row..=r.end.row).collect();
    let vals: Vec<Vec<Value>> =
        rows.iter().map(|x| keys.iter().map(|(c, _)| eng.value_in(wb, s, Pos::new(*x, *c))).collect()).collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|a, b| {
        keys.iter()
            .enumerate()
            .map(|(k, (_, d))| sort_order(&vals[*a][k], &vals[*b][k], *d))
            .find(|o| o.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let old: Vec<(Pos, Cell)> = s.cells_in(r).map(|(p, c)| (*p, c.clone())).collect();
    let notes: Vec<(Pos, Arc<str>)> =
        s.notes.iter().filter(|(p, _)| r.contains(**p)).map(|(p, n)| (*p, n.clone())).collect();
    let mut to = vec![0u32; rows.len()];
    for (new, o) in order.iter().enumerate() {
        to[*o] = r.start.row + new as u32;
    }
    let s = wb.sheet_mut(id).unwrap();
    old.iter().for_each(|(p, _)| {
        s.cells.remove(p);
    });
    notes.iter().for_each(|(p, _)| {
        s.notes.remove(p);
    });
    let dest = |p: Pos| Pos::new(to[(p.row - r.start.row) as usize], p.col);
    for (p, mut c) in old {
        let q = dest(p);
        if let Content::Formula(f) = &c.content {
            let d = q.row as i64 - p.row as i64;
            // Only references within the same row travel with it.
            c.content = Content::Formula(f.map_refs(|x| {
                let rg = x.range();
                let own = x.kind == RefKind::Cell || x.kind == RefKind::Range;
                (own && x.sheet.is_none() && rg.start.row == p.row && rg.end.row == p.row).then(|| x.translate(d, 0))
            }));
        }
        s.cells.insert(q, c);
    }
    for (p, n) in notes {
        s.notes.insert(dest(p), n);
    }
    Ok(())
}

/// The block of filled cells around `p`.
pub fn region(s: &Sheet, p: Pos) -> Range {
    let filled = |r: Range| s.cells_in(r).any(|(_, c)| c.content != Content::Empty);
    let mut r = Range::cell(p);
    loop {
        let old = r;
        let grow = [(-1, 0, 0, 0), (0, -1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1)];
        for (a, b, c, d) in grow {
            let (Some(x), Some(y)) = (r.start.offset(a, b), r.end.offset(c, d)) else { continue };
            let bigger = Range { start: x, end: y };
            // Include diagonal neighbours of the new edge.
            let edge = match (a, b, c, d) {
                (-1, ..) => Range::new(Pos::new(x.row, x.col.saturating_sub(1)), Pos::new(x.row, y.col + 1)),
                (_, -1, ..) => Range::new(Pos::new(x.row.saturating_sub(1), x.col), Pos::new(y.row + 1, x.col)),
                (_, _, 1, _) => Range::new(Pos::new(y.row, x.col.saturating_sub(1)), Pos::new(y.row, y.col + 1)),
                _ => Range::new(Pos::new(x.row.saturating_sub(1), y.col), Pos::new(y.row + 1, y.col)),
            };
            while filled(edge) && r != bigger {
                r = bigger;
            }
        }
        if r == old {
            return r;
        }
    }
}

/// Whether the first row looks like column titles.
pub fn has_header(wb: &Workbook, eng: &Engine, s: &Sheet, r: Range) -> bool {
    if r.rows() < 2 {
        return false;
    }
    let at = |row: u32, c: u32| eng.value_in(wb, s, Pos::new(row, c));
    let cols = r.start.col..=r.end.col;
    let all_text = cols.clone().all(|c| matches!(at(r.start.row, c), Value::Text(_) | Value::Empty));
    let below_differs = cols.clone().any(|c| matches!(at(r.start.row + 1, c), Value::Num(_) | Value::Bool(_)));
    let bold = |row: u32| s.style(Pos::new(row, r.start.col)).bold;
    all_text && (below_differs || bold(r.start.row) && !bold(r.start.row + 1))
}

pub fn shown(wb: &Workbook, eng: &Engine, s: &Sheet, p: Pos) -> String {
    numfmt::format(&eng.value_in(wb, s, p), &s.style(p).fmt).text
}

pub fn filter_texts(wb: &Workbook, eng: &Engine, s: &Sheet, f: &Filter, col: u32) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(r) = s.clip(f.range) {
        for row in r.start.row + 1..=r.end.row {
            // Offer what the other columns leave visible.
            let ok = f.excluded.iter().all(|(c, x)| *c == col || !x.contains(&shown(wb, eng, s, Pos::new(row, *c))));
            if ok {
                out.insert(shown(wb, eng, s, Pos::new(row, col)));
            }
        }
    }
    out
}

pub fn apply_filter(wb: &mut Workbook, eng: &Engine, id: SheetId) {
    let Some(s) = wb.sheet(id) else { return };
    let mut hide = OrdSet::new();
    if let Some(f) = &s.filter
        && let Some(r) = s.clip(f.range)
        && f.excluded.values().any(|x| !x.is_empty())
    {
        for row in r.start.row + 1..=r.end.row {
            if f.excluded.iter().any(|(c, x)| x.contains(&shown(wb, eng, s, Pos::new(row, *c)))) {
                hide.insert(row);
            }
        }
    }
    wb.sheet_mut(id).unwrap().filtered_rows = hide;
}

/// Removes repeated rows and returns how many were removed.
/// The pieces of the texts in the first column of `r`. Numbers and dates stay whole.
fn pieces(wb: &Workbook, eng: &Engine, s: &Sheet, r: Range, at: &str) -> Vec<(u32, Vec<String>)> {
    let Some(r) = s.clip(r).filter(|_| !at.is_empty()) else { return vec![] };
    (r.start.row..=r.end.row)
        .filter_map(|row| match eng.value_in(wb, s, Pos::new(row, r.start.col)) {
            // Several spaces in a row are one.
            Value::Text(t) if at == " " => Some((row, t.split_whitespace().map(String::from).collect())),
            Value::Text(t) => Some((row, t.split(at).map(|x| x.trim().to_string()).collect())),
            _ => None,
        })
        .filter(|x: &(u32, Vec<String>)| x.1.len() > 1)
        .collect()
}
/// How the first texts would come apart, and into how many columns all of them.
pub fn split_preview(wb: &Workbook, eng: &Engine, s: &Sheet, r: Range, at: &str) -> (Vec<Vec<String>>, usize) {
    let all = pieces(wb, eng, s, r, at);
    (all.iter().take(3).map(|x| x.1.clone()).collect(), all.iter().map(|x| x.1.len()).max().unwrap_or(0))
}
/// Splits the texts of a column. What stands to the right moves aside. Returns the cells that were filled.
pub fn split_column(wb: &mut Workbook, eng: &Engine, id: SheetId, r: Range, at: &str) -> Result<Range, String> {
    let s = wb.sheet(id).ok_or("")?;
    let all = pieces(wb, eng, s, r, at);
    let wide = all.iter().map(|x| x.1.len()).max().ok_or("No text in this column has this sign in it.")? as u32;
    if wide > 200 {
        return Err("This would make more than 200 columns.".into());
    }
    let col = r.start.col;
    let (first, last) = (all[0].0, all[all.len() - 1].0);
    let right = Pos::new(first, col).offset(0, wide as i64 - 1).ok_or("There is no room to the right.")?;
    let area = Range { start: Pos::new(first, col + 1), end: Pos::new(last, right.col) };
    if s.cells_in(area).any(|(_, c)| c.content != Content::Empty) {
        shift_lines(wb, id, Shift { axis: Axis::Col, at: col + 1, count: wide as i64 - 1 })?;
    }
    let s = wb.sheet_mut(id).ok_or("")?;
    for (row, parts) in all {
        for (i, t) in parts.iter().enumerate() {
            enter_lenient(s, Pos::new(row, col + i as u32), t);
        }
    }
    Ok(Range { start: Pos::new(first, col), end: Pos::new(last, right.col) })
}

pub fn remove_duplicates(wb: &mut Workbook, eng: &Engine, id: SheetId, r: Range, header: bool) -> usize {
    let Some(s) = wb.sheet(id) else { return 0 };
    let Some(r) = s.clip(r) else { return 0 };
    let first = r.start.row + header as u32;
    let mut seen = std::collections::HashSet::new();
    let mut keep = vec![];
    for row in first..=r.end.row {
        let key: Vec<String> = (r.start.col..=r.end.col)
            .map(|c| {
                let v = eng.value_in(wb, s, Pos::new(row, c));
                format!("{}{}", matches!(v, Value::Text(_)) as u8, v.plain().to_lowercase())
            })
            .collect();
        if seen.insert(key) {
            keep.push(row);
        }
    }
    let removed = (r.end.row + 1 - first) as usize - keep.len();
    if removed == 0 {
        return 0;
    }
    let old: Vec<(Pos, Cell)> = s
        .cells_in(Range::new(Pos::new(first, r.start.col), r.end))
        .map(|(p, c)| (*p, c.clone()))
        .collect();
    let s = wb.sheet_mut(id).unwrap();
    for (p, _) in &old {
        s.cells.remove(p);
    }
    for (p, c) in old {
        if let Ok(i) = keep.binary_search(&p.row) {
            let row = first + i as u32;
            let content = match &c.content {
                Content::Formula(f) => Content::Formula(f.translate(row as i64 - p.row as i64, 0)),
                x => x.clone(),
            };
            s.cells.insert(Pos::new(row, p.col), Cell { content, style: c.style });
        }
    }
    removed
}

#[derive(Clone, Default, Debug)]
pub struct FindOpts {
    pub text: String,
    pub case: bool,
    pub whole: bool,
    pub formulas: bool,
    pub all_sheets: bool,
}

/// Matching cells, row by row within each sheet.
pub fn find_all(wb: &Workbook, eng: &Engine, active: SheetId, o: &FindOpts) -> Vec<Key> {
    let mut out = vec![];
    if o.text.is_empty() {
        return out;
    }
    let fold = |t: &str| if o.case { t.to_string() } else { t.to_lowercase() };
    let needle = fold(&o.text);
    for s in wb.sheets.iter().filter(|s| o.all_sheets || s.id == active) {
        let mut hits: Vec<Pos> = s
            .cells
            .iter()
            .filter(|(p, c)| {
                if c.content == Content::Empty {
                    return false;
                }
                let t = fold(&if o.formulas { s.edit_text(**p) } else { shown(wb, eng, s, **p) });
                if o.whole { t == needle } else { t.contains(&needle) }
            })
            .map(|(p, _)| *p)
            .collect();
        hits.sort_by_key(|p| (p.row, p.col));
        out.extend(hits.into_iter().map(|p| (s.id, p)));
    }
    out
}

/// Replaces inside the editable text of one cell. Returns whether it changed.
pub fn replace_in(s: &mut Sheet, p: Pos, o: &FindOpts, with: &str) -> bool {
    let old = s.edit_text(p);
    let new = if o.whole {
        with.to_string()
    } else if o.case {
        old.replace(&o.text, with)
    } else {
        let (hay, needle): (Vec<char>, Vec<char>) = (old.chars().collect(), o.text.chars().collect());
        let eq = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
        let (mut res, mut i) = (String::new(), 0);
        while i < hay.len() {
            if i + needle.len() <= hay.len() && needle.iter().zip(&hay[i..]).all(|(a, b)| eq(*a, *b)) {
                res.push_str(with);
                i += needle.len();
            } else {
                res.push(hay[i]);
                i += 1;
            }
        }
        res
    };
    new != old && enter(s, p, &new).is_ok()
}

/// Checks a value against the validation rules of its cell.
pub fn validate(wb: &Workbook, eng: &Engine, s: &Sheet, p: Pos, v: &Value) -> Result<(), String> {
    let Some(rule) = s.validations.iter().find(|x| x.range.contains(p)) else { return Ok(()) };
    if v.is_empty() {
        return Ok(());
    }
    let number = |lo: f64, hi: f64, whole: bool| match v {
        Value::Num(n) if *n >= lo && *n <= hi && (!whole || n.fract() == 0.0) => Ok(()),
        _ => Err(format!("Enter a {} from {lo} to {hi}.", if whole { "whole number" } else { "number" })),
    };
    match &rule.kind {
        ValidKind::Whole(a, b) => number(*a, *b, true),
        ValidKind::Decimal(a, b) => number(*a, *b, false),
        ValidKind::TextLength(a, b) => {
            let n = v.plain().chars().count() as u32;
            if n >= *a && n <= *b { Ok(()) } else { Err(format!("Enter text with {a} to {b} characters.")) }
        }
        k => {
            let items = list_items(wb, eng, s, k);
            let t = v.plain().to_lowercase();
            if items.iter().any(|i| i.to_lowercase() == t) {
                Ok(())
            } else {
                Err("Choose one of the values in the list.".into())
            }
        }
    }
}

pub fn list_items(wb: &Workbook, eng: &Engine, s: &Sheet, k: &ValidKind) -> Vec<String> {
    match k {
        ValidKind::List(v) => v.clone(),
        ValidKind::ListRange(t) => match Formula::new(t) {
            Ok(f) => match eng.eval_at(wb, s.id, Pos::default(), (0, 0), &f.ast) {
                crate::engine::Val::A(a) => a.data.iter().filter(|v| !v.is_empty()).map(|v| v.plain()).collect(),
                crate::engine::Val::S(v) => vec![v.plain()],
                _ => vec![],
            },
            Err(_) => vec![],
        },
        _ => vec![],
    }
}
