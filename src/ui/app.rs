//! Application state and commands. Drawing is in the sibling modules.

use super::dialogs::Dialog;
use super::grid::{Axis2, Drag};
use crate::cond::Prepared;
use crate::engine::Engine;
use crate::formula::{self, Ref, RefKind, Tok};
use crate::model::*;
use crate::ops::{self, Clip, PasteMode, Shift};
use crate::{io, numfmt};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Sel {
    /// The active cell.
    pub anchor: Pos,
    /// The opposite corner of the current range.
    pub head: Pos,
    pub extra: Vec<Range>,
}

impl Sel {
    pub fn range(&self) -> Range {
        Range::new(self.anchor, self.head)
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub sel: Sel,
    /// Scroll offset in unzoomed pixels, past the frozen panes.
    pub scroll: (f64, f64),
}

#[derive(Clone)]
pub struct Edit {
    pub sheet: SheetId,
    pub pos: Pos,
    pub text: String,
    /// Typing directly into a cell: arrow keys finish the entry.
    pub quick: bool,
    pub in_bar: bool,
    /// Caret as a character index.
    pub caret: usize,
    pub set_caret: Option<usize>,
    pub focus: bool,
    /// Byte range of the reference that pointing is changing.
    pub point: Option<(usize, usize)>,
    pub point_sel: Option<(Pos, Pos)>,
    pub ac: usize,
    pub ac_closed: bool,
}

pub struct Snap {
    wb: Workbook,
    rev: u64,
    active: SheetId,
    sel: Sel,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub recent: Vec<PathBuf>,
    /// Animations. None follows the system.
    pub motion: Option<bool>,
    /// None follows Windows.
    pub dark: Option<bool>,
    /// What stands between the values of new `.csv` files.
    pub separator: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { recent: vec![], motion: None, dark: Some(true), separator: b',' }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    New,
    /// One of the finished sheets.
    Template(usize),
    Open(Option<PathBuf>),
    Quit,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    pub fn delta(self) -> (i64, i64) {
        match self {
            Dir::Up => (-1, 0),
            Dir::Down => (1, 0),
            Dir::Left => (0, -1),
            Dir::Right => (0, 1),
        }
    }
}

#[derive(Default)]
pub struct Cache {
    pub key: Option<(SheetId, u64, u64)>,
    pub rows: Arc<Axis2>,
    pub cols: Arc<Axis2>,
    pub cond: Vec<Prepared>,
    pub used: Option<Pos>,
}

pub struct App {
    pub wb: Workbook,
    pub eng: Engine,
    pub active: SheetId,
    pub views: HashMap<SheetId, View>,
    pub undo: Vec<Snap>,
    pub redo: Vec<Snap>,
    pub rev: u64,
    next_rev: u64,
    pub saved_rev: u64,
    pub edit: Option<Edit>,
    pub clip: Option<Clip>,
    /// The clip is still outlined and can be pasted with Enter.
    pub ants: bool,
    pub path: Option<PathBuf>,
    pub lossy: Vec<String>,
    pub dialog: Dialog,
    pub toast: Option<(String, f64)>,
    pub zoom: f32,
    pub drag: Drag,
    pub reveal: bool,
    pub cache: Cache,
    pub chart: Option<u64>,
    pub fit_rows: Vec<(SheetId, u32, u32)>,
    pub page_rows: u32,
    pub settings: Settings,
    /// Of the `.csv` file that is open.
    separator: Option<u8>,
    pub data_dir: Option<PathBuf>,
    pub recovery: Option<Recovery>,
    pub quit: bool,
    /// Asks the browser for a file; only used by the web version.
    pub pick: bool,
    pub rename: Option<(SheetId, String)>,
    pub painter: Option<Arc<Style>>,
    pub last_color: Rgb,
    pub last_fill: Rgb,
    pub now: f64,
    pub motion: super::motion::Motion,
    /// The graphics device in use, for the Help window.
    pub graphics: String,
    /// Where the active cell was drawn.
    pub cursor_rect: egui::Rect,
    /// Text typed into the name box.
    pub name_box: Option<String>,
    pub stats: Option<(StatsKey, Option<Stats>)>,
}

/// Seconds that a message stays in the status bar.
pub const TOAST_TIME: f64 = 4.0;

pub type StatsKey = (SheetId, u64, u64, Vec<Range>);
/// Sum, numbers, filled cells, lowest, highest.
pub type Stats = (f64, usize, usize, f64, f64);

#[cfg(not(target_arch = "wasm32"))]
pub use super::recovery::Recovery;
#[cfg(target_arch = "wasm32")]
pub use super::web::Recovery;

impl App {
    /// `data_dir` holds settings and recovery files; `None` keeps nothing.
    pub fn new(data_dir: Option<PathBuf>) -> App {
        let wb = Workbook::default();
        let settings = data_dir
            .as_ref()
            .and_then(|d| std::fs::read(d.join("settings.json")).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // The web version fills in its own settings and recovery.
        #[cfg(target_arch = "wasm32")]
        let (recovery, orphans): (Option<Recovery>, Vec<PathBuf>) = (None, vec![]);
        #[cfg(not(target_arch = "wasm32"))]
        let rdir = data_dir.as_ref().map(|d| d.join("recovery"));
        #[cfg(not(target_arch = "wasm32"))]
        let orphans = rdir.as_deref().map(Recovery::orphans).unwrap_or_default();
        #[cfg(not(target_arch = "wasm32"))]
        let recovery = rdir.as_deref().and_then(Recovery::new);
        App {
            eng: Engine::new(&wb),
            active: wb.sheets[0].id,
            wb,
            views: HashMap::new(),
            undo: vec![],
            redo: vec![],
            rev: 0,
            next_rev: 1,
            saved_rev: 0,
            edit: None,
            clip: None,
            ants: false,
            path: None,
            lossy: vec![],
            dialog: if orphans.is_empty() { Dialog::None } else { Dialog::Recover(orphans) },
            toast: None,
            zoom: 1.0,
            drag: Drag::None,
            reveal: true,
            cache: Cache::default(),
            chart: None,
            fit_rows: vec![],
            page_rows: 20,
            settings,
            separator: None,
            recovery,
            data_dir,
            quit: false,
            pick: false,
            rename: None,
            painter: None,
            last_color: [192, 40, 40],
            last_fill: [255, 230, 140],
            now: 0.0,
            motion: Default::default(),
            graphics: String::new(),
            cursor_rect: egui::Rect::ZERO,
            name_box: None,
            stats: None,
        }
    }

    // State access -----------------------------------------------------------

    pub fn sheet(&self) -> &Sheet {
        self.wb.sheet(self.active).unwrap_or(&self.wb.sheets[0])
    }
    pub fn view(&mut self) -> &mut View {
        self.views.entry(self.active).or_default()
    }
    pub fn sel(&self) -> Sel {
        self.views.get(&self.active).map(|v| v.sel.clone()).unwrap_or_default()
    }
    pub fn cursor(&self) -> Pos {
        self.sel().anchor
    }
    /// The current range, grown to cover merged cells.
    pub fn range(&self) -> Range {
        self.block().unwrap_or_else(|| self.grow(self.sel().range()))
    }
    /// A block in which Enter and Tab moved the active cell.
    fn block(&self) -> Option<Range> {
        let s = self.sel();
        (s.extra.len() == 1 && s.anchor == s.head && s.extra[0].contains(s.anchor)).then(|| s.extra[0])
    }
    pub fn grow(&self, mut r: Range) -> Range {
        if r.full_cols() || r.full_rows() {
            return r;
        }
        loop {
            let n = self.sheet().merges.iter().filter(|m| m.intersect(&r).is_some()).fold(r, |a, m| a.union(m));
            if n == r {
                return r;
            }
            r = n;
        }
    }
    pub fn ranges(&self) -> Vec<Range> {
        let mut v = if self.block().is_some() { vec![] } else { self.sel().extra };
        v.push(self.range());
        v
    }
    pub fn dirty(&self) -> bool {
        self.rev != self.saved_rev
    }
    pub fn title(&self) -> String {
        let n = self.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".into(), |n| n.to_string_lossy().to_string());
        format!("{}{n} - HexaGrid", if self.dirty() { "● " } else { "" })
    }
    pub fn animated(&self) -> bool {
        self.settings.motion.unwrap_or(!super::motion::reduced())
    }
    pub fn say(&mut self, t: impl Into<String>) {
        self.toast = Some((super::theme::keys(&t.into()), self.now + TOAST_TIME));
    }
    pub fn error(&mut self, t: impl Into<String>) {
        self.dialog = Dialog::Message(t.into());
    }

    // Selection --------------------------------------------------------------

    pub fn select(&mut self, p: Pos) {
        let p = self.sheet().merge_at(p).map_or(p, |m| m.start);
        self.chart = None;
        self.view().sel = Sel { anchor: p, head: p, extra: vec![] };
        self.reveal = true;
    }
    pub fn select_range(&mut self, r: Range) {
        self.chart = None;
        self.view().sel = Sel { anchor: r.start, head: r.end, extra: vec![] };
    }
    pub fn extend_to(&mut self, p: Pos) {
        self.view().sel.head = p;
        self.reveal = true;
    }

    fn step(&self, p: Pos, d: Dir) -> Pos {
        let s = self.sheet();
        let (dr, dc) = d.delta();
        let mut q = p;
        // Leave a merged area at its far side, and skip hidden lines.
        if let Some(m) = s.merge_at(p) {
            q = match d {
                Dir::Down => Pos::new(m.end.row, p.col),
                Dir::Right => Pos::new(p.row, m.end.col),
                Dir::Up => Pos::new(m.start.row, p.col),
                Dir::Left => Pos::new(p.row, m.start.col),
            };
        }
        loop {
            match q.offset(dr, dc) {
                Some(n) => q = n,
                None => return p,
            }
            if s.row_height(q.row) > 0.0 && s.col_width(q.col) > 0.0 {
                return q;
            }
        }
    }

    /// Ctrl+arrow: the edge of the current block, or the next filled cell.
    fn jump(&self, p: Pos, d: Dir) -> Pos {
        let s = self.sheet();
        let filled = |p: Pos| *s.content(p) != Content::Empty;
        let next = self.step(p, d);
        if next == p {
            return p;
        }
        if filled(p) && filled(next) {
            let mut q = next;
            loop {
                let n = self.step(q, d);
                if n == q || !filled(n) {
                    return q;
                }
                q = n;
            }
        }
        let used = s.used().unwrap_or_default();
        let mut q = next;
        loop {
            if filled(q) {
                return q;
            }
            let past = q.row > used.row && d == Dir::Down || q.col > used.col && d == Dir::Right;
            if past {
                return match d {
                    Dir::Down => Pos::new(MAX_ROWS - 1, p.col),
                    _ => Pos::new(p.row, MAX_COLS - 1),
                };
            }
            let n = self.step(q, d);
            if n == q {
                return q;
            }
            q = n;
        }
    }

    pub fn arrow(&mut self, d: Dir, ctrl: bool, shift: bool) {
        let sel = self.sel();
        let from = if shift { sel.head } else { sel.anchor };
        let to = if ctrl { self.jump(from, d) } else { self.step(from, d) };
        if shift { self.extend_to(to) } else { self.select(to) }
    }

    /// Enter and Tab move inside a selected block, otherwise to the next cell.
    pub fn advance(&mut self, d: Dir) {
        let r = self.range();
        let c = self.cursor();
        if r.is_cell() || self.sheet().merge_at(r.start) == Some(r) {
            let n = self.step(c, d);
            return self.select(n);
        }
        let (w, h) = (r.cols() as i64, r.rows() as i64);
        let (x, y) = ((c.col - r.start.col) as i64, (c.row - r.start.row) as i64);
        let by_col = matches!(d, Dir::Up | Dir::Down);
        let fwd = if matches!(d, Dir::Down | Dir::Right) { 1 } else { -1 };
        let i = (if by_col { x * h + y } else { y * w + x } + fwd).rem_euclid(w * h);
        let (x, y) = if by_col { (i / h, i % h) } else { (i % w, i / w) };
        let p = Pos::new(r.start.row + y as u32, r.start.col + x as u32);
        self.view().sel = Sel { anchor: p, head: p, extra: vec![r] };
        self.reveal = true;
    }

    // Changes and undo -------------------------------------------------------

    fn snap(&self) -> Snap {
        Snap { wb: self.wb.clone(), rev: self.rev, active: self.active, sel: self.sel() }
    }

    /// Runs one undoable change. An error leaves the workbook untouched.
    pub fn change<R>(&mut self, f: impl FnOnce(&mut Workbook, &Engine) -> Result<R, String>) -> Option<R> {
        let old = self.snap();
        match f(&mut self.wb, &self.eng) {
            Ok(r) => {
                self.eng.sync(&old.wb, &self.wb);
                self.undo.push(old);
                if self.undo.len() > 200 {
                    self.undo.remove(0);
                }
                self.redo.clear();
                self.rev = self.next_rev;
                self.next_rev += 1;
                if self.wb.sheet(self.active).is_none() {
                    self.active = self.wb.sheets[0].id;
                }
                Some(r)
            }
            Err(e) => {
                self.wb = old.wb;
                if !e.is_empty() {
                    self.error(e);
                }
                None
            }
        }
    }

    pub fn on_sheet<R>(&mut self, f: impl FnOnce(&mut Sheet) -> R) -> Option<R> {
        let id = self.active;
        self.change(|wb, _| wb.sheet_mut(id).map(f).ok_or(String::new()))
    }

    fn restore(&mut self, s: Snap) {
        let old = std::mem::replace(&mut self.wb, s.wb);
        self.eng.sync(&old, &self.wb);
        self.rev = s.rev;
        self.active = s.active;
        self.view().sel = s.sel;
        self.chart = None;
        self.ants = false;
        self.reveal = true;
    }
    pub fn do_undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            let cur = self.snap();
            self.redo.push(cur);
            self.restore(s);
        }
    }
    pub fn do_redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            let cur = self.snap();
            self.undo.push(cur);
            self.restore(s);
        }
    }

    // Editing ----------------------------------------------------------------

    pub fn begin_edit(&mut self, typed: Option<&str>, in_bar: bool) {
        let pos = self.cursor();
        let text = typed.map_or_else(|| self.sheet().edit_text(pos), String::from);
        let n = text.chars().count();
        self.chart = None;
        self.edit = Some(Edit {
            sheet: self.active,
            pos,
            text,
            quick: typed.is_some(),
            in_bar,
            caret: n,
            set_caret: Some(n),
            focus: true,
            point: None,
            point_sel: None,
            ac: 0,
            ac_closed: false,
        });
        self.reveal = true;
    }

    /// Stores the edited text. Returns false if it was refused.
    pub fn commit(&mut self) -> bool {
        self.commit_to(false)
    }

    pub fn commit_to(&mut self, whole_selection: bool) -> bool {
        let Some(e) = self.edit.clone() else { return true };
        if self.wb.sheet(e.sheet).is_none() {
            self.edit = None;
            return true;
        }
        self.active = e.sheet;
        let s = self.sheet();
        if !whole_selection && e.text == s.edit_text(e.pos) {
            self.edit = None;
            return true;
        }
        let (c, _) = match ops::parse_entry(&e.text) {
            Ok(c) => c,
            Err(m) => {
                // Show where the problem is, and put the caret there.
                let body = e.text.trim_start().trim_start_matches('=').trim_start();
                let at = formula::Formula::new(body).map_or_else(|x| x.at, |_| 0);
                let near: String = body.get(at..).unwrap_or_default().chars().take(12).collect();
                let place = if near.is_empty() { "at the end".to_string() } else { format!("at: {near}") };
                if let Some(ed) = &mut self.edit {
                    let skip = e.text.len() - body.len();
                    ed.caret = e.text.get(..skip + at).map_or(ed.caret, |t| t.chars().count());
                    ed.set_caret = Some(ed.caret);
                    ed.quick = false;
                }
                self.error(format!("{m}\nThe problem is {place}\n\nTo enter this as text, start with an apostrophe (')."));
                return false;
            }
        };
        if let Content::Value(v) = &c
            && let Err(m) = ops::validate(&self.wb, &self.eng, s, e.pos, v)
        {
            self.error(m);
            return false;
        }
        let targets = if whole_selection { self.ranges() } else { vec![Range::cell(e.pos)] };
        if targets.iter().map(|r| r.count()).sum::<u64>() > 1_000_000 {
            self.error("The selection is too large to fill.");
            return false;
        }
        self.edit = None;
        self.change(|wb, _| {
            let s = wb.sheet_mut(e.sheet).unwrap();
            for r in &targets {
                for p in r.iter() {
                    ops::enter(s, p, &e.text)?;
                    if p != e.pos
                        && let Content::Formula(f) = s.content(p).clone()
                    {
                        let f = f.translate(p.row as i64 - e.pos.row as i64, p.col as i64 - e.pos.col as i64);
                        s.set_content(p, Content::Formula(f));
                    }
                }
            }
            if e.text.contains('\n') {
                ops::restyle(s, Range::cell(e.pos), |_, st| st.wrap = true);
            }
            Ok(())
        });
        if e.text.contains('\n') || self.sheet().style(e.pos).wrap {
            self.fit_rows.push((e.sheet, e.pos.row, e.pos.row));
        }
        true
    }

    pub fn cancel_edit(&mut self) {
        if let Some(e) = self.edit.take() {
            self.active = e.sheet;
        }
    }

    /// Whether a click on a cell should insert its reference.
    pub fn can_point(&self) -> bool {
        let Some(e) = &self.edit else { return false };
        if !e.text.starts_with('=') {
            return false;
        }
        let at = byte_at(&e.text, e.caret);
        e.point.is_some_and(|p| p.1 == at)
            || e.text[..at].trim_end().ends_with(['=', '(', '+', '-', '*', '/', '^', '&', ',', ';', '<', '>', ':', '{'])
    }

    pub fn point_at(&mut self, a: Pos, b: Pos) {
        let other = self.edit.as_ref().is_some_and(|e| e.sheet != self.active);
        let sheet = other.then(|| self.sheet().name.clone());
        let r = self.grow(Range::new(a, b));
        let Some(e) = &mut self.edit else { return };
        let t = Ref::from_range(r, sheet).print();
        let at = byte_at(&e.text, e.caret);
        let (s, z) = e.point.filter(|p| p.1 == at).unwrap_or((at, at));
        e.text.replace_range(s..z, &t);
        e.point = Some((s, s + t.len()));
        e.point_sel = Some((a, b));
        e.caret = e.text[..s + t.len()].chars().count();
        e.set_caret = Some(e.caret);
        e.focus = true;
    }

    /// Arrow keys while a reference can be inserted.
    pub fn point_arrow(&mut self, d: Dir, shift: bool) {
        let (a, b) = self.edit.as_ref().and_then(|e| e.point_sel.filter(|_| e.point.is_some())).unwrap_or_else(|| {
            let p = self.cursor();
            (p, p)
        });
        let n = self.step(b, d);
        self.point_at(if shift { a } else { n }, n);
    }

    /// F4: A1 → $A$1 → A$1 → $A1.
    pub fn cycle_abs(&mut self) {
        let Some(e) = &mut self.edit else { return };
        if !e.text.starts_with('=') {
            return;
        }
        let at = byte_at(&e.text, e.caret);
        let Some(t) = formula::lex(&e.text).into_iter().find(|t| matches!(t.tok, Tok::Ref(_)) && t.start <= at && at <= t.end) else {
            return;
        };
        let Tok::Ref(mut r) = t.tok else { return };
        let next = match (r.a.abs_col, r.a.abs_row, r.kind) {
            (c, _, RefKind::Cols) => (!c, false),
            (_, w, RefKind::Rows) => (false, !w),
            (false, false, _) => (true, true),
            (true, true, _) => (false, true),
            (false, true, _) => (true, false),
            (true, false, _) => (false, false),
        };
        for c in [&mut r.a, &mut r.b] {
            (c.abs_col, c.abs_row) = next;
        }
        let new = r.print();
        e.text.replace_range(t.start..t.end, &new);
        e.caret = e.text[..t.start + new.len()].chars().count();
        e.set_caret = Some(e.caret);
        e.point = None;
    }

    // Clipboard --------------------------------------------------------------

    /// Returns the text for the system clipboard.
    pub fn copy(&mut self, cut: bool) -> Option<String> {
        if self.ranges().len() > 1 {
            self.say("Copy works on one block of cells at a time.");
            return None;
        }
        let r = self.range();
        match ops::copy(&self.wb, &self.eng, self.active, r, cut) {
            Some(c) => {
                let t = c.text.clone();
                self.clip = Some(c);
                self.ants = true;
                Some(t)
            }
            None => {
                self.error("The selection is too large to copy.");
                None
            }
        }
    }

    pub fn paste_text(&mut self, t: &str) {
        let norm = |s: &str| s.replace("\r\n", "\n").trim_end_matches('\n').to_string();
        if self.clip.as_ref().is_some_and(|c| norm(&c.text) == norm(t)) {
            return self.paste_clip(PasteMode::All);
        }
        let (id, r) = (self.active, self.range());
        if t.is_empty() {
            return;
        }
        if let Some(r) = self.change(|wb, _| ops::paste_text(wb.sheet_mut(id).unwrap(), r, t)) {
            self.select_range(r);
        }
    }

    pub fn paste_clip(&mut self, mode: PasteMode) {
        let Some(c) = self.clip.clone() else {
            return self.say("Copy some cells first.");
        };
        let (id, r) = (self.active, self.range());
        if c.cut && mode != PasteMode::All {
            return self.say("Cut cells can only be pasted as a whole.");
        }
        if let Some(r) = self.change(|wb, _| ops::paste(wb, &c, id, r, mode)) {
            self.select_range(r);
            if c.cut {
                self.clip = None;
                self.ants = false;
            }
        }
    }

    // Formats and structure --------------------------------------------------

    pub fn restyle(&mut self, f: impl Fn(Pos, &mut Style)) {
        let rs = self.ranges();
        if rs.iter().any(|r| !r.full_cols() && !r.full_rows() && r.count() > 2_000_000) {
            return self.error("The selection is too large. Select whole columns instead.");
        }
        self.on_sheet(|s| rs.iter().for_each(|r| ops::restyle(s, *r, &f)));
        let id = self.active;
        self.fit_rows.extend(rs.iter().filter(|r| r.rows() < 2000).map(|r| (id, r.start.row, r.end.row)));
    }

    pub fn style(&self) -> Arc<Style> {
        self.sheet().style(self.cursor()).clone()
    }

    pub fn toggle(&mut self, get: fn(&mut Style) -> &mut bool) {
        let mut cur = (*self.style()).clone();
        let on = !*get(&mut cur);
        self.restyle(|_, s| *get(s) = on);
    }

    pub fn borders(&mut self, kind: Borders2, color: Rgb) {
        for r in self.ranges() {
            let id = self.active;
            self.change(|wb, _| {
                let s = wb.sheet_mut(id).ok_or("")?;
                let edge = |p: Pos| [p.row == r.start.row, p.col == r.end.col, p.row == r.end.row, p.col == r.start.col];
                ops::restyle(s, r, |p, st| {
                    let e = edge(p);
                    for i in 0..4 {
                        let line = |thick| Some(Border { thick, color });
                        match kind {
                            Borders2::None => st.borders[i] = None,
                            Borders2::All => st.borders[i] = line(false),
                            Borders2::Outer if e[i] => st.borders[i] = line(false),
                            Borders2::Thick if e[i] => st.borders[i] = line(true),
                            Borders2::Bottom if i == 2 && e[i] => st.borders[i] = line(false),
                            Borders2::Top if i == 0 && e[i] => st.borders[i] = line(false),
                            _ => {}
                        }
                    }
                });
                Ok(())
            });
        }
    }

    pub fn clear(&mut self, contents: bool, formats: bool) {
        let rs = self.ranges();
        self.on_sheet(|s| rs.iter().for_each(|r| ops::clear(s, *r, contents, formats)));
    }

    pub fn merge(&mut self) {
        let r = self.range();
        if r.is_cell() || r.full_cols() || r.full_rows() {
            return self.say("Select two or more cells to merge.");
        }
        if self.sheet().merges.iter().any(|m| r.contains_range(m)) {
            self.on_sheet(|s| s.merges.retain(|m| !r.contains_range(m)));
            return;
        }
        self.on_sheet(|s| {
            // The first filled cell provides the content.
            let first = r.iter().find(|p| *s.content(*p) != Content::Empty);
            let c = first.map(|p| s.content(p).clone()).unwrap_or_default();
            ops::clear(s, r, true, false);
            s.set_content(r.start, c);
            ops::restyle(s, Range::cell(r.start), |_, st| st.h = HAlign::Center);
            s.merges.push(r);
        });
        self.select(r.start);
    }

    pub fn lines(&mut self, axis: ops::Axis, insert: bool, after: bool) {
        let r = self.range();
        let (a, b) = if axis == ops::Axis::Row { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
        let n = (b - a + 1) as i64;
        if !insert && b - a + 1 == if axis == ops::Axis::Row { MAX_ROWS } else { MAX_COLS } {
            return self.say("The whole sheet cannot be deleted this way.");
        }
        let sh = Shift { axis, at: if after { b + 1 } else { a }, count: if insert { n } else { -n } };
        let id = self.active;
        self.change(|wb, _| ops::shift_lines(wb, id, sh));
        self.ants = false;
        self.clip = None;
    }

    pub fn hide(&mut self, axis: ops::Axis, on: bool) {
        let r = self.range();
        self.on_sheet(|s| {
            let (set, a, b) = match axis {
                ops::Axis::Row => (&mut s.hidden_rows, r.start.row, r.end.row),
                _ => (&mut s.hidden_cols, r.start.col, r.end.col),
            };
            if on {
                (a..=b.min(a + 100_000)).for_each(|i| {
                    set.insert(i);
                });
            } else {
                *set = set.iter().copied().filter(|i| *i < a || *i > b).collect();
            }
        });
    }

    pub fn freeze(&mut self, rows: u32, cols: u32) {
        self.on_sheet(|s| s.freeze = (rows, cols));
        self.view().scroll = (0.0, 0.0);
    }

    pub fn fill_dir(&mut self, d: Dir) {
        let r = self.range();
        let (src, dst) = match d {
            Dir::Down if r.rows() > 1 => (Range { end: Pos::new(r.start.row, r.end.col), ..r }, r),
            Dir::Right if r.cols() > 1 => (Range { end: Pos::new(r.end.row, r.start.col), ..r }, r),
            Dir::Down if r.start.row > 0 => (Range { start: Pos::new(r.start.row - 1, r.start.col), end: Pos::new(r.start.row - 1, r.end.col) }, r),
            Dir::Right if r.start.col > 0 => (Range { start: Pos::new(r.start.row, r.start.col - 1), end: Pos::new(r.end.row, r.start.col - 1) }, r),
            _ => return,
        };
        self.fill(src, src.union(&dst), true);
    }

    pub fn fill(&mut self, src: Range, dst: Range, copy: bool) {
        if dst.count() > 2_000_000 {
            return self.error("The area is too large to fill.");
        }
        self.on_sheet(|s| ops::fill(s, src, dst, copy));
        self.select_range(dst);
    }

    /// Alt+=: sums the numbers above, or to the left.
    pub fn autosum(&mut self, func: &str) {
        let r = self.range();
        if !r.is_cell() && !r.full_cols() && !r.full_rows() {
            // A selected block gets totals in the row below it.
            let row = r.end.row + 1;
            if row >= MAX_ROWS {
                return;
            }
            let last_empty = (r.start.col..=r.end.col).all(|c| *self.sheet().content(Pos::new(r.end.row, c)) == Content::Empty);
            let (end, row) = if last_empty && r.rows() > 1 { (r.end.row - 1, r.end.row) } else { (r.end.row, row) };
            self.on_sheet(|s| {
                for c in r.start.col..=r.end.col {
                    let col = Range::new(Pos::new(r.start.row, c), Pos::new(end, c));
                    ops::enter_lenient(s, Pos::new(row, c), &format!("={func}({})", col.name()));
                }
            });
            return;
        }
        let p = r.start;
        let s = self.sheet();
        let is_num = |q: Pos| matches!(self.eng.value_in(&self.wb, s, q), Value::Num(_));
        let run = |dr: i64, dc: i64| {
            let last = p.offset(dr, dc).filter(|q| is_num(*q))?;
            let mut q = last;
            while let Some(n) = q.offset(dr, dc).filter(|q| is_num(*q)) {
                q = n;
            }
            Some(Range::new(q, last).name())
        };
        let arg = run(-1, 0).or(run(0, -1)).unwrap_or_default();
        let t = format!("={func}({arg})");
        self.begin_edit(Some(&t), false);
        if let Some(e) = &mut self.edit {
            e.caret = t.chars().count() - 1;
            e.set_caret = Some(e.caret);
            e.point = (!arg.is_empty()).then(|| (t.len() - 1 - arg.len(), t.len() - 1));
        }
    }

    // Data -------------------------------------------------------------------

    /// The selection, or the block around a single cell; and whether it has titles.
    pub fn table(&self) -> (Range, bool) {
        let s = self.sheet();
        let r = self.range();
        let r = if r.is_cell() { ops::region(s, r.start) } else { s.clip(r).unwrap_or(r) };
        (r, ops::has_header(&self.wb, &self.eng, s, r))
    }

    pub fn sort(&mut self, desc: bool) {
        let col = self.cursor().col;
        let (r, header) = match &self.sheet().filter {
            Some(f) if f.range.contains(self.cursor()) => (f.range, true),
            _ => self.table(),
        };
        self.sort_by(r, header, &[(col, desc)]);
    }

    pub fn sort_by(&mut self, r: Range, header: bool, keys: &[(u32, bool)]) {
        if header && r.rows() < 2 {
            return;
        }
        let body = Range { start: Pos::new(r.start.row + header as u32, r.start.col), end: r.end };
        let id = self.active;
        self.change(|wb, eng| ops::sort_rows(wb, eng, id, body, keys));
        self.refilter();
    }

    /// Applies the filter to the current values, as part of the last change.
    fn refilter(&mut self) {
        if self.sheet().filter.is_some() {
            let old = self.wb.clone();
            ops::apply_filter(&mut self.wb, &self.eng, self.active);
            self.eng.sync(&old, &self.wb);
        }
    }

    pub fn toggle_filter(&mut self) {
        if self.sheet().filter.is_some() {
            self.on_sheet(|s| {
                s.filter = None;
                s.filtered_rows = Default::default();
            });
            return;
        }
        let (r, _) = self.table();
        if r.rows() < 2 {
            return self.say("Select a table with a title row first.");
        }
        self.on_sheet(|s| s.filter = Some(Filter { range: r, excluded: Default::default() }));
    }

    pub fn set_filter(&mut self, col: u32, excluded: std::collections::BTreeSet<String>) {
        let id = self.active;
        self.change(|wb, eng| {
            let f = wb.sheet_mut(id).and_then(|s| s.filter.as_mut()).ok_or("")?;
            if excluded.is_empty() {
                f.excluded.remove(&col);
            } else {
                f.excluded.insert(col, excluded);
            }
            ops::apply_filter(wb, eng, id);
            Ok(())
        });
    }

    pub fn dedupe(&mut self) {
        let (r, header) = self.table();
        let id = self.active;
        if let Some(n) = self.change(|wb, eng| Ok(ops::remove_duplicates(wb, eng, id, r, header))) {
            self.select_range(r);
            self.say(match n {
                0 => "No duplicate rows found.".into(),
                1 => "1 duplicate row removed.".to_string(),
                n => format!("{n} duplicate rows removed."),
            });
        }
    }

    pub fn split(&mut self, r: Range, at: &str) -> bool {
        let id = self.active;
        let done = self.change(|wb, eng| ops::split_column(wb, eng, id, r, at));
        if let Some(r) = done {
            self.select_range(r);
            self.say(&format!("Split into {} columns.", r.cols()));
        }
        done.is_some()
    }

    /// Makes a summary, or makes the one on this sheet differently.
    pub fn summarize(&mut self, o: &ops::Summary, change: bool) {
        let id = self.active;
        if change {
            self.change(|wb, eng| ops::update_summary(wb, eng, id, o));
        } else if let Some(new) = self.change(|wb, eng| ops::summarize(wb, eng, o)) {
            self.active = new;
        }
    }

    pub fn update_summaries(&mut self) {
        match self.change(ops::update_summaries) {
            Some(1) => self.say("The summary is up to date."),
            Some(n) => self.say(format!("{n} summaries are up to date.")),
            None => {}
        }
    }

    pub fn add_chart(&mut self, kind: ChartKind) {
        let (r, _) = self.table();
        let series = super::charts::series_from(&self.wb, &self.eng, self.active, r, kind == ChartKind::Scatter);
        if series.is_empty() || self.sheet().clip(r).is_none() {
            return self.say("Select the cells for the chart first.");
        }
        let s = self.sheet();
        let id = s.charts.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        // Place it to the right of the data.
        let x = (0..=r.end.col.min(200)).map(|c| s.col_width(c) as f64).sum::<f64>() + 24.0;
        let y = self.cache.rows.pos(r.start.row) + 8.0;
        let title = match &series[..] {
            [one] => one.name_ref.map_or(one.name.clone(), |(i, p)| self.eng.value(&self.wb, i, p).plain()),
            _ => String::new(),
        };
        let c = Chart { id, kind, title, series, x, y, w: 460.0, h: 290.0 };
        self.on_sheet(|s| s.charts.push(c));
        self.chart = Some(id);
    }

    pub fn delete_chart(&mut self) {
        if let Some(id) = self.chart.take() {
            self.on_sheet(|s| s.charts.retain(|c| c.id != id));
        }
    }

    // Sheets -----------------------------------------------------------------

    pub fn activate(&mut self, id: SheetId) {
        if self.active == id {
            return;
        }
        // A formula may point into other sheets.
        if self.edit.as_ref().is_some_and(|e| e.text.starts_with('=')) {
            if let Some(e) = &mut self.edit {
                e.in_bar = true;
                e.focus = true;
                e.set_caret = Some(e.caret);
            }
        } else if !self.commit() {
            return;
        }
        self.active = id;
        self.chart = None;
    }

    pub fn next_sheet(&mut self, d: i64) {
        let i = self.wb.sheets.iter().position(|s| s.id == self.active).unwrap_or(0) as i64 + d;
        if let Some(s) = usize::try_from(i).ok().and_then(|i| self.wb.sheets.get(i)) {
            self.activate(s.id);
        }
    }

    pub fn add_sheet(&mut self) {
        let at = self.wb.sheets.iter().position(|s| s.id == self.active).map_or(0, |i| i + 1);
        if let Some(id) = self.change(|wb, _| Ok(wb.add_sheet(at))) {
            self.active = id;
        }
    }

    pub fn delete_sheet(&mut self, id: SheetId) {
        if self.wb.sheets.len() < 2 {
            return self.say("A workbook needs at least one sheet.");
        }
        self.change(|wb, _| {
            ops::delete_sheet(wb, id);
            Ok(())
        });
        self.say("Sheet deleted. Press Ctrl+Z to bring it back.");
    }

    pub fn rename_sheet(&mut self, id: SheetId, name: &str) {
        let name = name.trim();
        if self.wb.sheet(id).is_none_or(|s| s.name == name) {
            return;
        }
        match self.wb.check_sheet_name(id, name) {
            Err(e) => self.error(e),
            Ok(()) => {
                self.change(|wb, _| {
                    ops::rename_sheet(wb, id, name);
                    Ok(())
                });
            }
        }
    }

    /// Text typed into the name box: a cell, a range, a name, or a new name.
    pub fn go_to(&mut self, t: &str) {
        let t = t.trim();
        if t.is_empty() {
            return;
        }
        let target = formula::parse_full_ref(t).or_else(|| {
            let f = self.wb.names.get(&t.to_uppercase())?;
            formula::parse_full_ref(&f.text)
        });
        if let Some(r) = target {
            if let Some(n) = &r.sheet {
                match self.wb.sheet_by_name(n).map(|s| s.id) {
                    Some(id) => self.activate(id),
                    None => return self.say(format!("There is no sheet named {n}.")),
                }
            }
            self.select(r.range().start);
            self.select_range(r.range());
            self.reveal = true;
            return;
        }
        let sheet = self.sheet().name.clone();
        let mut r = Ref::from_range(self.range(), Some(sheet));
        for c in [&mut r.a, &mut r.b] {
            (c.abs_col, c.abs_row) = (true, true);
        }
        self.define_name(t, &r.print());
    }

    pub fn define_name(&mut self, name: &str, target: &str) -> bool {
        let ok = matches!(&formula::lex(name)[..], [t] if matches!(&t.tok, Tok::Name(n) if n == name))
            && !name.contains('.')
            && !name.starts_with(|c: char| c.is_ascii_digit());
        if !ok {
            self.error("A name can use letters, digits and underscores, starts with a letter, and must not look like a cell.");
            return false;
        }
        match formula::Formula::arc(target.trim_start_matches('=')) {
            Ok(f) => {
                self.change(|wb, _| {
                    wb.names.insert(name.to_uppercase(), f);
                    Ok(())
                });
                self.say(format!("Name {name} defined."));
                true
            }
            Err(e) => {
                self.error(e.msg);
                false
            }
        }
    }

    // Files ------------------------------------------------------------------

    pub fn guard(&mut self, next: Next) {
        if !self.commit() {
            return;
        }
        if self.dirty() { self.dialog = Dialog::Unsaved(next) } else { self.proceed(next) }
    }

    pub fn proceed(&mut self, next: Next) {
        match next {
            Next::New => self.load_book(Workbook::default(), None, vec![]),
            Next::Template(i) => self.load_book(crate::templates::ALL[i].1(), None, vec![]),
            Next::Open(Some(p)) => self.open(&p),
            #[cfg(target_arch = "wasm32")]
            Next::Open(None) => self.pick = true,
            #[cfg(not(target_arch = "wasm32"))]
            Next::Open(None) => {
                let f = rfd::FileDialog::new()
                    .add_filter("Spreadsheets", &[io::EXT, "hexa", "xlsx", "xlsm", "xls", "xlsb", "ods", "csv", "tsv", "json", "txt"])
                    .add_filter("All files", &["*"]);
                if let Some(p) = f.pick_file() {
                    self.open(&p);
                }
            }
            Next::Quit => {
                self.saved_rev = self.rev;
                self.quit = true;
            }
        }
    }

    pub fn load_book(&mut self, wb: Workbook, path: Option<PathBuf>, lossy: Vec<String>) {
        self.separator = None;
        self.eng = Engine::new(&wb);
        self.active = wb.sheets[0].id;
        self.wb = wb;
        self.views.clear();
        self.undo.clear();
        self.redo.clear();
        self.rev = self.next_rev;
        self.next_rev += 1;
        self.saved_rev = self.rev;
        (self.edit, self.clip, self.chart, self.ants) = (None, None, None, false);
        self.path = path;
        self.lossy = lossy;
        self.cache = Cache::default();
        self.motion.reset();
        self.reveal = true;
        if let Some(r) = &mut self.recovery {
            r.clear();
            r.rev = self.rev;
        }
    }

    pub fn open(&mut self, p: &Path) {
        #[cfg(target_arch = "wasm32")]
        let loaded = io::read(p, &super::web::take_file());
        #[cfg(not(target_arch = "wasm32"))]
        let loaded = io::load(p);
        match loaded {
            Ok(l) => {
                let warn = l.warnings.clone();
                // Macro and template files are never overwritten; they save as a new file.
                let keep = matches!(io::extension(p).as_str(), "xlsx" | io::EXT | "hexa" | "csv" | "tsv" | "tab" | "txt");
                let separator = l.separator;
                self.load_book(l.wb, keep.then(|| p.to_path_buf()), l.warnings);
                self.separator = separator;
                self.remember(p);
                if !warn.is_empty() {
                    self.dialog = Dialog::Lossy { items: warn, saving: false };
                }
            }
            Err(e) => {
                self.settings.recent.retain(|r| r != p || r.exists());
                self.error(format!("Cannot open {}.\n{e}", p.display()));
            }
        }
    }

    fn remember(&mut self, p: &Path) {
        // Browsers give no path to come back to.
        if cfg!(target_arch = "wasm32") {
            return;
        }
        let p = std::path::absolute(p).unwrap_or(p.to_path_buf());
        self.settings.recent.retain(|r| *r != p);
        self.settings.recent.insert(0, p);
        self.settings.recent.truncate(10);
        self.save_settings();
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save_settings(&self) {
        if let Ok(t) = serde_json::to_string(&self.settings) {
            super::web::save_settings(&t);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_settings(&self) {
        if let Some(d) = &self.data_dir
            && let Ok(b) = serde_json::to_vec_pretty(&self.settings)
        {
            let _ = std::fs::create_dir_all(d);
            let _ = io::write_atomic(&d.join("settings.json"), &b);
        }
    }

    /// What stands between the values of a `.csv` file: as in the file that is open, or else as chosen.
    pub fn separator(&self) -> u8 {
        self.separator.unwrap_or(self.settings.separator)
    }
    pub fn set_separator(&mut self, s: u8) {
        self.settings.separator = s;
        self.separator = None;
    }

    /// Returns true when the workbook is on disk.
    pub fn save(&mut self) -> bool {
        if !self.commit() {
            return false;
        }
        let Some(p) = self.path.clone() else { return self.save_as() };
        if !self.lossy.is_empty() {
            self.dialog = Dialog::Lossy { items: self.lossy.clone(), saving: true };
            return false;
        }
        self.save_to(&p)
    }

    pub fn save_as(&mut self) -> bool {
        if !self.commit() {
            return false;
        }
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |s| s.to_string_lossy().to_string());
        #[cfg(target_arch = "wasm32")]
        {
            let ext = self.path.as_ref().map(|p| io::extension(p)).unwrap_or_default();
            let ext = ["xlsx", "csv", "tsv"].into_iter().find(|e| *e == ext).unwrap_or(io::EXT);
            self.dialog = Dialog::Download { name, ext, then: None };
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        let f = rfd::FileDialog::new()
            .add_filter("HexaGrid workbook", &[io::EXT])
            .add_filter("Excel workbook", &["xlsx"])
            .add_filter("CSV, current sheet", &["csv"])
            .add_filter("Tab-separated text, current sheet", &["tsv"])
            .add_filter("Web page, current sheet", &["html"])
            .set_file_name(name);
        #[cfg(not(target_arch = "wasm32"))]
        match f.save_file() {
            Some(mut p) => {
                if p.extension().is_none() {
                    p.set_extension(io::EXT);
                }
                self.save_to(&p)
            }
            None => false,
        }
    }

    pub fn save_to(&mut self, p: &Path) -> bool {
        #[cfg(target_arch = "wasm32")]
        let saved = io::encode(p, &self.wb, &self.eng, self.active, self.separator()).map(|b| super::web::save_file(p, &b));
        #[cfg(not(target_arch = "wasm32"))]
        let saved = io::save(p, &self.wb, &self.eng, self.active, self.separator());
        if let Err(e) = saved {
            self.error(e);
            return false;
        }
        let ext = io::extension(p);
        if ext == "html" || ext == "htm" {
            self.say("Web page exported.");
            return false;
        }
        self.path = Some(p.to_path_buf());
        self.lossy.clear();
        self.saved_rev = self.rev;
        self.remember(p);
        if let Some(r) = &mut self.recovery {
            r.clear();
            r.rev = self.rev;
        }
        let text_only = !matches!(ext.as_str(), "xlsx" | "hexa" | io::EXT);
        self.say(if text_only { "Saved. This file type keeps only the values of the current sheet." } else if cfg!(target_arch = "wasm32") { "Saved to your downloads." } else { "Saved." });
        true
    }

    pub fn print(&mut self, ctx: &egui::Context) {
        if !self.commit() {
            return;
        }
        let html = io::to_html(&self.wb, &self.eng, self.active, true);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            super::web::print(&html);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let p = std::env::temp_dir().join(format!("HexaGrid-print-{}.html", std::process::id()));
        #[cfg(not(target_arch = "wasm32"))]
        match std::fs::write(&p, html) {
            Ok(()) => {
                let path = p.display().to_string().replace('\\', "/").replace(' ', "%20");
                let url = format!("file:///{}", path.trim_start_matches('/'));
                ctx.open_url(egui::OpenUrl::new_tab(url));
                self.say("The print page opens in your browser.");
            }
            Err(e) => self.error(format!("Cannot prepare the page for printing: {e}")),
        }
    }

    /// Stores unsaved work every 30 seconds.
    pub fn autosave(&mut self) {
        let (rev, now, dirty) = (self.rev, self.now, self.dirty());
        if let Some(r) = &mut self.recovery
            && dirty
            && r.rev != rev
            && now - r.at > 30.0
            && let Ok(b) = io::to_json(&self.wb)
            && r.store(&b)
        {
            (r.rev, r.at) = (rev, now);
        }
    }

    pub fn recover(&mut self, doc: &Path) {
        match Recovery::read(doc).and_then(|b| io::from_json(&b)) {
            Ok(wb) => {
                self.load_book(wb, None, vec![]);
                // Counts as unsaved until the user saves it.
                self.saved_rev = u64::MAX;
                Recovery::discard(doc);
                self.say("Unsaved work recovered. Save it to keep it.");
            }
            Err(e) => self.error(format!("The recovery file cannot be read: {e}")),
        }
    }

    /// Statistics for the status bar.
    pub fn compute_stats(&self) -> Option<Stats> {
        let rs = self.ranges();
        if rs.len() == 1 && rs[0].is_cell() {
            return None;
        }
        let (mut sum, mut n, mut filled, mut lo, mut hi) = (0.0, 0, 0, f64::MAX, f64::MIN);
        for r in rs {
            self.eng.for_each(&self.wb, self.active, r, |_, v| {
                filled += !v.is_empty() as usize;
                if let Value::Num(x) = v {
                    sum += x;
                    n += 1;
                    lo = f64::min(lo, x);
                    hi = f64::max(hi, x);
                }
            });
        }
        Some((sum, n, filled, lo, hi))
    }

    pub fn decimals(&mut self, d: i32) {
        let v = self.eng.value(&self.wb, self.active, self.cursor());
        let n = if let Value::Num(n) = v { Some(n) } else { None };
        let f = numfmt::change_decimals(&self.style().fmt, d, n);
        self.restyle(|_, s| s.fmt = f.clone());
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum Borders2 {
    None,
    All,
    Outer,
    Thick,
    Bottom,
    Top,
}

/// Byte offset of a character index.
pub fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |x| x.0)
}
