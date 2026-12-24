//! Recalculation: dependency tracking, ordering, cycles and spilled arrays.

use crate::formula::{Expr, Op, Ref, RefKind};
use crate::functions;
use crate::model::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<Value>,
}

impl Array {
    pub fn new(rows: usize, cols: usize, data: Vec<Value>) -> Self {
        debug_assert_eq!(rows * cols, data.len());
        Array { rows, cols, data }
    }
    pub fn get(&self, r: usize, c: usize) -> &Value {
        &self.data[r * self.cols + c]
    }
    /// Element access with 1-wide dimensions repeated.
    pub fn broadcast(&self, r: usize, c: usize) -> Value {
        let r = if self.rows == 1 { 0 } else { r };
        let c = if self.cols == 1 { 0 } else { c };
        if r < self.rows && c < self.cols { self.get(r, c).clone() } else { Value::Err(ErrKind::NA) }
    }
    pub fn row(&self, r: usize) -> &[Value] {
        &self.data[r * self.cols..(r + 1) * self.cols]
    }
    pub fn transpose(&self) -> Array {
        let mut d = Vec::with_capacity(self.data.len());
        for c in 0..self.cols {
            for r in 0..self.rows {
                d.push(self.get(r, c).clone());
            }
        }
        Array::new(self.cols, self.rows, d)
    }
}

#[derive(Clone, Debug)]
pub enum Val {
    S(Value),
    A(Arc<Array>),
    R(SheetId, Range),
}

impl Val {
    pub fn err(e: ErrKind) -> Val {
        Val::S(Value::Err(e))
    }
    pub fn arr(rows: usize, cols: usize, data: Vec<Value>) -> Val {
        if data.is_empty() {
            Val::err(ErrKind::Calc)
        } else if data.len() == 1 {
            Val::S(data.into_iter().next().unwrap())
        } else {
            Val::A(Arc::new(Array::new(rows, cols, data)))
        }
    }
}

type SpillCells = HashMap<SheetId, BTreeMap<Pos, (Pos, Value)>>;

#[derive(Default)]
pub struct Engine {
    values: RefCell<HashMap<Key, Value>>,
    pending: RefCell<HashMap<SheetId, BTreeSet<Pos>>>,
    running: RefCell<HashSet<Key>>,
    spill_cells: RefCell<SpillCells>,
    spill_ranges: RefCell<HashMap<Key, Range>>,
    blocked: RefCell<HashSet<Key>>,
    changed_spills: RefCell<Vec<(SheetId, Range, Pos)>>,
    cell_deps: HashMap<Key, Vec<Key>>,
    range_deps: HashMap<SheetId, Vec<(Range, Key)>>,
    precs: HashMap<Key, Vec<(SheetId, Range)>>,
    volatile: HashSet<Key>,
    ids: HashMap<String, SheetId>,
    extent: (u32, u32),
    /// Increases whenever any value may have changed.
    pub generation: u64,
}

impl Engine {
    pub fn new(wb: &Workbook) -> Engine {
        let mut e = Engine::default();
        e.rebuild(wb);
        e
    }

    /// Value of a cell: constant, calculated or spilled.
    pub fn value(&self, wb: &Workbook, sheet: SheetId, p: Pos) -> Value {
        wb.sheet(sheet).map_or(Value::Err(ErrKind::Ref), |s| self.value_in(wb, s, p))
    }

    pub fn value_in(&self, wb: &Workbook, s: &Sheet, p: Pos) -> Value {
        match s.content(p) {
            Content::Value(v) => v.clone(),
            Content::Formula(_) => self.formula_value(wb, (s.id, p)),
            Content::Empty => self.spilled(s.id, p).map_or(Value::Empty, |x| x.1),
        }
    }

    fn formula_value(&self, wb: &Workbook, key: Key) -> Value {
        if self.running.borrow().contains(&key) {
            return Value::Err(ErrKind::Circ);
        }
        // Only references made at run time (OFFSET, INDIRECT) get here early.
        if self.is_pending(key) {
            if self.running.borrow().len() > 60 {
                return Value::Err(ErrKind::Circ);
            }
            self.evaluate(wb, key);
        }
        self.values.borrow().get(&key).cloned().unwrap_or_default()
    }

    fn is_pending(&self, k: Key) -> bool {
        self.pending.borrow().get(&k.0).is_some_and(|s| s.contains(&k.1))
    }

    /// The anchor and value if `p` is filled by a spilled array.
    pub fn spilled(&self, sheet: SheetId, p: Pos) -> Option<(Pos, Value)> {
        self.spill_cells.borrow().get(&sheet)?.get(&p).cloned()
    }

    pub fn spill_range(&self, sheet: SheetId, anchor: Pos) -> Option<Range> {
        self.spill_ranges.borrow().get(&(sheet, anchor)).copied()
    }

    /// Visits every non-empty value in a range, column by column.
    pub fn for_each(&self, wb: &Workbook, sheet: SheetId, r: Range, mut f: impl FnMut(Pos, Value)) {
        let Some(s) = wb.sheet(sheet) else { return };
        for (p, c) in s.cells_in(r) {
            match &c.content {
                Content::Empty => {}
                Content::Value(v) => f(*p, v.clone()),
                Content::Formula(_) => f(*p, self.formula_value(wb, (sheet, *p))),
            }
        }
        let extra: Vec<(Pos, Value)> = match self.spill_cells.borrow().get(&sheet) {
            Some(m) if !m.is_empty() => {
                m.range(r.start..=r.end).filter(|(p, _)| r.contains(**p)).map(|(p, v)| (*p, v.1.clone())).collect()
            }
            _ => return,
        };
        for (p, v) in extra {
            f(p, v);
        }
    }

    pub fn sheet_id(&self, name: &str) -> Option<SheetId> {
        self.ids.get(name).copied().or_else(|| self.ids.get(&name.to_lowercase()).copied())
    }

    /// Whole rows and columns are cut to the used area of the workbook.
    pub fn clip(&self, r: Range) -> Range {
        let mut r = r;
        if r.full_cols() {
            r.end.row = self.extent.0;
        }
        if r.full_rows() {
            r.end.col = self.extent.1;
        }
        r.end.row = r.end.row.max(r.start.row);
        r.end.col = r.end.col.max(r.start.col);
        r
    }

    fn precedents(&self, wb: &Workbook, sheet: SheetId, e: &Expr, out: &mut Vec<(SheetId, Range)>, vol: &mut bool, depth: u32) {
        let mut go = |e: &Expr| self.precedents(wb, sheet, e, out, vol, depth);
        match e {
            Expr::Lit(_) => {}
            Expr::Ref(r) | Expr::Spill(r) => {
                let id = match &r.sheet {
                    Some(n) => self.sheet_id(n),
                    None => Some(sheet),
                };
                if let Some(id) = id {
                    out.push((id, r.range()));
                }
            }
            Expr::Name(n) => {
                if depth < 10
                    && let Some(f) = wb.names.get(&n.to_uppercase())
                {
                    self.precedents(wb, sheet, &f.ast, out, vol, depth + 1);
                }
            }
            Expr::Neg(a) | Expr::Pos(a) | Expr::Pct(a) => go(a),
            Expr::Bin(_, a, b) => {
                go(a);
                go(b);
            }
            Expr::Array(rows) => rows.iter().flatten().for_each(go),
            Expr::Call(n, args) => {
                args.iter().for_each(&mut go);
                *vol |= functions::is_volatile(n);
            }
        }
    }

    fn unlink(&mut self, k: Key) {
        for (sid, r) in self.precs.remove(&k).unwrap_or_default() {
            if r.is_cell() {
                if let Some(v) = self.cell_deps.get_mut(&(sid, r.start)) {
                    v.retain(|x| *x != k);
                }
            } else if let Some(v) = self.range_deps.get_mut(&sid) {
                v.retain(|x| x.1 != k);
            }
        }
        self.volatile.remove(&k);
        self.values.borrow_mut().remove(&k);
        self.blocked.borrow_mut().remove(&k);
        self.clear_spill(k);
    }

    fn link(&mut self, wb: &Workbook, k: Key, e: &Expr) {
        let (mut out, mut vol) = (vec![], false);
        self.precedents(wb, k.0, e, &mut out, &mut vol, 0);
        for (sid, r) in &out {
            if r.is_cell() {
                self.cell_deps.entry((*sid, r.start)).or_default().push(k);
            } else {
                self.range_deps.entry(*sid).or_default().push((*r, k));
            }
        }
        self.precs.insert(k, out);
        if vol {
            self.volatile.insert(k);
        }
    }

    fn update_extent(&mut self, wb: &Workbook) {
        let mut e = (0, 0);
        for s in &wb.sheets {
            if let Some(u) = s.used() {
                e = (u.row.max(e.0), u.col.max(e.1));
            }
        }
        for r in self.spill_ranges.borrow().values() {
            e = (r.end.row.max(e.0), r.end.col.max(e.1));
        }
        self.extent = e;
    }

    /// Recalculates everything.
    pub fn rebuild(&mut self, wb: &Workbook) {
        let generation = self.generation + 1;
        *self = Engine { generation, ..Default::default() };
        for s in &wb.sheets {
            self.ids.insert(s.name.clone(), s.id);
            self.ids.insert(s.name.to_lowercase(), s.id);
        }
        let mut dirty = HashSet::new();
        for s in &wb.sheets {
            for (p, c) in s.cells.iter() {
                if let Content::Formula(f) = &c.content {
                    self.link(wb, (s.id, *p), &f.ast);
                    dirty.insert((s.id, *p));
                }
            }
        }
        self.run(wb, dirty);
    }

    /// Brings the engine from `old` to `new`, recalculating only what is affected.
    pub fn sync(&mut self, old: &Workbook, new: &Workbook) {
        let shape = |w: &Workbook| w.sheets.iter().map(|s| (s.id, s.name.clone())).collect::<BTreeSet<_>>();
        if shape(old) != shape(new) || old.names != new.names {
            return self.rebuild(new);
        }
        let mut changed: Vec<Key> = vec![];
        let mut hidden = false;
        for s in &new.sheets {
            let o = old.sheet(s.id).unwrap();
            hidden |= o.filtered_rows != s.filtered_rows || o.hidden_rows != s.hidden_rows;
            if o.cells.ptr_eq(&s.cells) {
                continue;
            }
            for d in o.cells.diff(&s.cells) {
                use imbl::ordmap::DiffItem::*;
                match d {
                    Add(p, c) | Remove(p, c) if c.content != Content::Empty => changed.push((s.id, *p)),
                    Update { old: (_, a), new: (p, b) } if a.content != b.content => changed.push((s.id, *p)),
                    _ => {}
                }
            }
        }
        if changed.is_empty() && !hidden {
            return;
        }
        if changed.len() > 3000 {
            return self.rebuild(new);
        }
        self.generation += 1;
        let mut dirty: HashSet<Key> = self.volatile.iter().chain(self.blocked.borrow().iter()).copied().collect();
        for k in &changed {
            self.unlink(*k);
            if let Content::Formula(f) = new.sheet(k.0).unwrap().content(k.1) {
                self.link(new, *k, &f.ast);
                dirty.insert(*k);
            }
            if let Some((anchor, _)) = self.spilled(k.0, k.1) {
                dirty.insert((k.0, anchor));
            }
        }
        // Unlinking dropped spills whose readers must update as well.
        let spills = std::mem::take(&mut *self.changed_spills.borrow_mut());
        self.spill_readers(&spills, &mut dirty);
        dirty.retain(|k| self.precs.contains_key(k));
        self.dependents(changed, &mut dirty);
        self.run(new, dirty);
    }

    /// Recalculates volatile functions such as NOW and RAND.
    pub fn recalc_volatile(&mut self, wb: &Workbook) {
        if !self.volatile.is_empty() {
            self.generation += 1;
            let d = self.volatile.clone();
            self.run(wb, d);
        }
    }

    fn spill_readers(&self, spills: &[(SheetId, Range, Pos)], out: &mut HashSet<Key>) {
        for (sid, r, anchor) in spills {
            for (dr, k) in self.range_deps.get(sid).into_iter().flatten() {
                if dr.intersect(r).is_some() && *k != (*sid, *anchor) {
                    out.insert(*k);
                }
            }
            for p in r.iter().filter(|p| p != anchor) {
                out.extend(self.cell_deps.get(&(*sid, p)).into_iter().flatten());
            }
        }
    }

    fn dependents(&self, start: Vec<Key>, dirty: &mut HashSet<Key>) {
        let mut queue: Vec<Key> = start;
        queue.extend(dirty.iter().copied());
        while let Some(k) = queue.pop() {
            let singles = self.cell_deps.get(&k).into_iter().flatten();
            let ranges = self
                .range_deps
                .get(&k.0)
                .into_iter()
                .flatten()
                .filter(|(r, _)| r.contains(k.1))
                .map(|(_, k)| k);
            for d in singles.chain(ranges) {
                if dirty.insert(*d) {
                    queue.push(*d);
                }
            }
        }
    }

    fn run(&mut self, wb: &Workbook, mut dirty: HashSet<Key>) {
        self.update_extent(wb);
        self.dependents(vec![], &mut dirty);
        for pass in 0..12 {
            if dirty.is_empty() {
                break;
            }
            self.pass(wb, &dirty);
            // Cells that read a spilled area run again once it is known.
            let spills = std::mem::take(&mut *self.changed_spills.borrow_mut());
            if spills.is_empty() || pass == 11 {
                break;
            }
            self.update_extent(wb);
            dirty = self.blocked.borrow().clone();
            self.spill_readers(&spills, &mut dirty);
            self.dependents(vec![], &mut dirty);
        }
    }

    fn pass(&self, wb: &Workbook, dirty: &HashSet<Key>) {
        {
            let mut p = self.pending.borrow_mut();
            p.clear();
            for k in dirty {
                p.entry(k.0).or_default().insert(k.1);
            }
        }
        enum Step {
            Enter(Key),
            Exit(Key),
        }
        let mut entered: HashSet<Key> = HashSet::new();
        let mut circular: HashSet<Key> = HashSet::new();
        let mut order: Vec<Key> = dirty.iter().copied().collect();
        order.sort_unstable();
        for root in order {
            let mut stack = vec![Step::Enter(root)];
            while let Some(step) = stack.pop() {
                match step {
                    Step::Enter(k) => {
                        if !self.is_pending(k) || !entered.insert(k) {
                            continue;
                        }
                        stack.push(Step::Exit(k));
                        let pending = self.pending.borrow();
                        for (sid, r) in self.precs.get(&k).into_iter().flatten() {
                            let Some(set) = pending.get(sid) else { continue };
                            let mut visit = |p: Pos| {
                                let q = (*sid, p);
                                if entered.contains(&q) {
                                    // Still pending and already entered: an ancestor.
                                    circular.insert(k);
                                } else {
                                    stack.push(Step::Enter(q));
                                }
                            };
                            if r.is_cell() {
                                if set.contains(&r.start) {
                                    visit(r.start);
                                }
                            } else {
                                set.range(r.start..=r.end).filter(|p| r.contains(**p)).for_each(|p| visit(*p));
                            }
                        }
                    }
                    Step::Exit(k) => {
                        if circular.contains(&k) {
                            self.pending.borrow_mut().get_mut(&k.0).unwrap().remove(&k.1);
                            self.clear_spill(k);
                            self.values.borrow_mut().insert(k, Value::Err(ErrKind::Circ));
                        } else if self.is_pending(k) {
                            self.evaluate(wb, k);
                        }
                    }
                }
            }
        }
    }

    fn clear_spill(&self, k: Key) {
        if let Some(r) = self.spill_ranges.borrow_mut().remove(&k) {
            if let Some(m) = self.spill_cells.borrow_mut().get_mut(&k.0) {
                for p in r.iter() {
                    if m.get(&p).is_some_and(|x| x.0 == k.1) {
                        m.remove(&p);
                    }
                }
            }
            self.changed_spills.borrow_mut().push((k.0, r, k.1));
        }
    }

    fn evaluate(&self, wb: &Workbook, k: Key) {
        if let Some(s) = self.pending.borrow_mut().get_mut(&k.0) {
            s.remove(&k.1);
        }
        let Some(sheet) = wb.sheet(k.0) else { return };
        let Content::Formula(f) = sheet.content(k.1) else { return };
        if let Some(v) = &f.cached {
            self.values.borrow_mut().insert(k, v.clone());
            return;
        }
        self.running.borrow_mut().insert(k);
        let ev = Ev::new(self, wb, k.0, k.1);
        let v = ev.eval(&f.ast);
        let v = ev.deref(v);
        self.running.borrow_mut().remove(&k);
        let zero = |v: &Value| if v.is_empty() { Value::Num(0.0) } else { v.clone() };
        let old = self.spill_ranges.borrow().get(&k).copied();
        let result = match v {
            Val::A(a) => {
                let end = k.1.offset(a.rows as i64 - 1, a.cols as i64 - 1);
                let range = end.map(|e| Range::new(k.1, e));
                let free = range.is_some_and(|r| {
                    sheet.cells_in(r).all(|(p, c)| *p == k.1 || c.content == Content::Empty)
                        && !self.spill_cells.borrow().get(&k.0).is_some_and(|m| {
                            m.range(r.start..=r.end).any(|(p, x)| r.contains(*p) && x.0 != k.1)
                        })
                });
                if let (Some(r), true) = (range, free) {
                    let same = old == Some(r) && {
                        let cells = self.spill_cells.borrow();
                        let m = cells.get(&k.0);
                        r.iter().zip(&a.data).skip(1).all(|(p, v)| {
                            m.and_then(|m| m.get(&p)).is_some_and(|x| x.1 == zero(v))
                        })
                    };
                    if !same {
                        self.clear_spill(k);
                        let mut cells = self.spill_cells.borrow_mut();
                        let m = cells.entry(k.0).or_default();
                        for (p, v) in r.iter().zip(&a.data).skip(1) {
                            m.insert(p, (k.1, zero(v)));
                        }
                        self.spill_ranges.borrow_mut().insert(k, r);
                        self.changed_spills.borrow_mut().push((k.0, r, k.1));
                    }
                    self.blocked.borrow_mut().remove(&k);
                    zero(&a.data[0])
                } else {
                    self.clear_spill(k);
                    self.blocked.borrow_mut().insert(k);
                    Value::Err(ErrKind::Spill)
                }
            }
            Val::S(v) => {
                self.clear_spill(k);
                self.blocked.borrow_mut().remove(&k);
                zero(&v)
            }
            Val::R(..) => unreachable!("deref removes references"),
        };
        self.values.borrow_mut().insert(k, result);
    }

    /// Evaluates an expression as if it were in `at`. `shift` moves relative
    /// references, which conditional formats need.
    pub fn eval_at(&self, wb: &Workbook, sheet: SheetId, at: Pos, shift: (i64, i64), e: &Expr) -> Val {
        let mut ev = Ev::new(self, wb, sheet, at);
        ev.shift = shift;
        let v = ev.eval(e);
        ev.deref(v)
    }
}

/// Evaluation context of one formula.
pub struct Ev<'a> {
    pub eng: &'a Engine,
    pub wb: &'a Workbook,
    pub sheet: SheetId,
    pub pos: Pos,
    pub shift: (i64, i64),
    pub lets: RefCell<Vec<(String, Val)>>,
    name_depth: std::cell::Cell<u32>,
}

impl<'a> Ev<'a> {
    fn new(eng: &'a Engine, wb: &'a Workbook, sheet: SheetId, pos: Pos) -> Self {
        Ev { eng, wb, sheet, pos, shift: (0, 0), lets: RefCell::default(), name_depth: Default::default() }
    }

    pub fn resolve(&self, r: &Ref) -> Result<(SheetId, Range), ErrKind> {
        let id = match &r.sheet {
            Some(n) => self.eng.sheet_id(n).ok_or(ErrKind::Ref)?,
            None => self.sheet,
        };
        if self.shift != (0, 0) {
            return Ok((id, r.translate(self.shift.0, self.shift.1).ok_or(ErrKind::Ref)?.range()));
        }
        Ok((id, r.range()))
    }

    pub fn eval(&self, e: &Expr) -> Val {
        match e {
            Expr::Lit(v) => Val::S(v.clone()),
            Expr::Ref(r) => match self.resolve(r) {
                Ok((s, r)) => Val::R(s, r),
                Err(e) => Val::err(e),
            },
            Expr::Spill(r) => match self.resolve(r) {
                Ok((s, r)) => match self.eng.spill_range(s, r.start) {
                    Some(r) => Val::R(s, r),
                    None => Val::err(ErrKind::Ref),
                },
                Err(e) => Val::err(e),
            },
            Expr::Name(n) => {
                if let Some(v) = self.lets.borrow().iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(n)) {
                    return v.1.clone();
                }
                match self.wb.names.get(&n.to_uppercase()) {
                    Some(f) if self.name_depth.get() < 20 => {
                        self.name_depth.set(self.name_depth.get() + 1);
                        let v = self.eval(&f.ast);
                        self.name_depth.set(self.name_depth.get() - 1);
                        v
                    }
                    Some(_) => Val::err(ErrKind::Circ),
                    None => Val::err(ErrKind::Name),
                }
            }
            Expr::Pos(a) => self.eval(a),
            Expr::Neg(a) => self.map1(self.eval(a), |v| num(v).map(|n| Value::Num(-n))),
            Expr::Pct(a) => self.map1(self.eval(a), |v| num(v).map(|n| Value::Num(n / 100.0))),
            Expr::Bin(op, a, b) => {
                let (a, b) = (self.eval(a), self.eval(b));
                self.map2(a, b, |a, b| binary(*op, a, b))
            }
            Expr::Array(rows) => {
                let data = rows.iter().flatten().map(|e| self.scalar(e)).collect();
                Val::arr(rows.len(), rows[0].len(), data)
            }
            Expr::Call(n, args) => functions::call(self, n, args),
        }
    }

    /// Reads references, so the result is a scalar or an array.
    pub fn deref(&self, v: Val) -> Val {
        match v {
            Val::R(s, r) if r.is_cell() => Val::S(self.eng.value(self.wb, s, r.start)),
            Val::R(s, r) => match self.read(s, r) {
                Ok(a) => Val::A(Arc::new(a)),
                Err(e) => Val::err(e),
            },
            Val::A(a) if a.data.len() == 1 => Val::S(a.data[0].clone()),
            v => v,
        }
    }

    fn read(&self, s: SheetId, r: Range) -> Result<Array, ErrKind> {
        let r = self.eng.clip(r);
        if r.count() > 8_000_000 {
            return Err(ErrKind::Num);
        }
        let (rows, cols) = (r.rows() as usize, r.cols() as usize);
        let mut data = vec![Value::Empty; rows * cols];
        self.eng.for_each(self.wb, s, r, |p, v| {
            data[(p.row - r.start.row) as usize * cols + (p.col - r.start.col) as usize] = v;
        });
        Ok(Array::new(rows, cols, data))
    }

    pub fn array(&self, v: Val) -> Result<Arc<Array>, ErrKind> {
        match self.deref(v) {
            Val::A(a) => Ok(a),
            Val::S(Value::Err(e)) => Err(e),
            Val::S(v) => Ok(Arc::new(Array::new(1, 1, vec![v]))),
            Val::R(..) => unreachable!(),
        }
    }

    pub fn first(&self, v: Val) -> Value {
        match v {
            Val::R(s, r) => self.eng.value(self.wb, s, r.start),
            Val::A(a) => a.data[0].clone(),
            Val::S(v) => v,
        }
    }

    pub fn scalar(&self, e: &Expr) -> Value {
        self.first(self.eval(e))
    }

    pub fn map1(&self, v: Val, f: impl Fn(&Value) -> Result<Value, ErrKind>) -> Val {
        let f = |v: &Value| f(v).unwrap_or_else(Value::Err);
        match self.deref(v) {
            Val::A(a) => Val::arr(a.rows, a.cols, a.data.iter().map(f).collect()),
            Val::S(v) => Val::S(f(&v)),
            Val::R(..) => unreachable!(),
        }
    }

    fn map2(&self, a: Val, b: Val, f: impl Fn(&Value, &Value) -> Result<Value, ErrKind>) -> Val {
        self.map_n(&[a, b], |v| f(&v[0], &v[1]))
    }

    /// Applies a scalar function element by element over all arguments.
    pub fn map_n(&self, args: &[Val], f: impl Fn(&[Value]) -> Result<Value, ErrKind>) -> Val {
        let args: Vec<Val> = args.iter().map(|v| self.deref(v.clone())).collect();
        let (mut rows, mut cols) = (1, 1);
        for a in &args {
            if let Val::A(a) = a {
                rows = rows.max(a.rows);
                cols = cols.max(a.cols);
            }
        }
        let at = |r: usize, c: usize| -> Value {
            let v: Vec<Value> = args
                .iter()
                .map(|a| match a {
                    Val::A(a) => a.broadcast(r, c),
                    Val::S(v) => v.clone(),
                    Val::R(..) => unreachable!(),
                })
                .collect();
            f(&v).unwrap_or_else(Value::Err)
        };
        if rows * cols == 1 {
            return Val::S(at(0, 0));
        }
        Val::arr(rows, cols, (0..rows * cols).map(|i| at(i / cols, i % cols)).collect())
    }
}

pub fn num(v: &Value) -> Result<f64, ErrKind> {
    match v {
        Value::Num(n) => Ok(*n),
        Value::Empty => Ok(0.0),
        Value::Bool(b) => Ok(*b as u8 as f64),
        Value::Err(e) => Err(*e),
        Value::Text(t) => match crate::numfmt::parse_input(t) {
            (Value::Num(n), _) if !t.starts_with('\'') => Ok(n),
            _ => Err(ErrKind::Value),
        },
    }
}

pub fn text(v: &Value) -> Result<String, ErrKind> {
    match v {
        Value::Err(e) => Err(*e),
        v => Ok(v.plain()),
    }
}

pub fn truth(v: &Value) -> Result<bool, ErrKind> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Num(n) => Ok(*n != 0.0),
        Value::Empty => Ok(false),
        Value::Err(e) => Err(*e),
        Value::Text(t) if t.eq_ignore_ascii_case("true") => Ok(true),
        Value::Text(t) if t.eq_ignore_ascii_case("false") => Ok(false),
        Value::Text(_) => Err(ErrKind::Value),
    }
}

/// Excel ordering: numbers, then text, then booleans, then errors.
pub fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    let rank = |v: &Value| match v {
        Value::Empty | Value::Num(_) => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        Value::Err(_) => 3,
    };
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => {
            // Hide binary noise, as Excel does at 15 digits.
            if (x - y).abs() <= x.abs().max(y.abs()) * 1e-15 { Equal } else { x.partial_cmp(y).unwrap_or(Equal) }
        }
        (Value::Text(x), Value::Text(y)) => {
            if x.is_ascii() && y.is_ascii() {
                x.bytes().map(|b| b.to_ascii_lowercase()).cmp(y.bytes().map(|b| b.to_ascii_lowercase()))
            } else {
                x.to_lowercase().cmp(&y.to_lowercase())
            }
        }
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Empty, Value::Empty) => Equal,
        (Value::Empty, Value::Num(y)) => 0.0.partial_cmp(y).unwrap_or(Equal),
        (Value::Num(x), Value::Empty) => x.partial_cmp(&0.0).unwrap_or(Equal),
        (Value::Empty, Value::Text(y)) => if y.is_empty() { Equal } else { Less },
        (Value::Text(x), Value::Empty) => if x.is_empty() { Equal } else { Greater },
        (Value::Empty, Value::Bool(y)) => false.cmp(y),
        (Value::Bool(x), Value::Empty) => x.cmp(&false),
        _ => rank(a).cmp(&rank(b)),
    }
}

pub fn finite(n: f64) -> Result<Value, ErrKind> {
    if n.is_finite() { Ok(Value::Num(n)) } else { Err(ErrKind::Num) }
}

fn binary(op: Op, a: &Value, b: &Value) -> Result<Value, ErrKind> {
    use std::cmp::Ordering::*;
    if let Value::Err(e) = a {
        return Err(*e);
    }
    if let Value::Err(e) = b {
        return Err(*e);
    }
    match op {
        Op::Cat => Ok(Value::text(text(a)? + &text(b)?)),
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            let o = compare(a, b);
            Ok(Value::Bool(match op {
                Op::Eq => o == Equal,
                Op::Ne => o != Equal,
                Op::Lt => o == Less,
                Op::Le => o != Greater,
                Op::Gt => o == Greater,
                _ => o != Less,
            }))
        }
        _ => {
            let (x, y) = (num(a)?, num(b)?);
            match op {
                Op::Add | Op::Sub => {
                    let y = if op == Op::Sub { -y } else { y };
                    let s = x + y;
                    // 0.1+0.2-0.3 shows as 0.
                    finite(if s.abs() < x.abs().max(y.abs()) * 1e-15 { 0.0 } else { s })
                }
                Op::Mul => finite(x * y),
                Op::Div if y == 0.0 => Err(ErrKind::Div0),
                Op::Div => finite(x / y),
                Op::Pow if x == 0.0 && y == 0.0 => Err(ErrKind::Num),
                Op::Pow if x == 0.0 && y < 0.0 => Err(ErrKind::Div0),
                _ => finite(x.powf(y)),
            }
        }
    }
}

pub fn is_plain_cell(e: &Expr) -> bool {
    matches!(e, Expr::Ref(r) if r.kind == RefKind::Cell)
}
