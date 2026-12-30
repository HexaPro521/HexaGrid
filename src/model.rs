//! Workbook data model. Every container is either small or a persistent
//! (structurally shared) map, so cloning a workbook for undo is cheap.

use crate::formula::Formula;
use imbl::{OrdMap, OrdSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLS: u32 = 16_384;
pub const DEFAULT_COL_W: f32 = 88.0;
/// Columns whose width is always written to and read from xlsx files.
pub const STD_COLS: u32 = 100;
pub const DEFAULT_ROW_H: f32 = 22.0;

pub type SheetId = u32;
pub type Key = (SheetId, Pos);

/// Ordered column-first, so scanning a column is a contiguous map range.
#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Default, Serialize, Deserialize)]
pub struct Pos {
    pub col: u32,
    pub row: u32,
}

impl Pos {
    pub const fn new(row: u32, col: u32) -> Self {
        Pos { col, row }
    }
    pub fn name(self) -> String {
        format!("{}{}", col_name(self.col), self.row + 1)
    }
    pub fn offset(self, dr: i64, dc: i64) -> Option<Pos> {
        let r = self.row as i64 + dr;
        let c = self.col as i64 + dc;
        ((0..MAX_ROWS as i64).contains(&r) && (0..MAX_COLS as i64).contains(&c))
            .then(|| Pos::new(r as u32, c as u32))
    }
}

pub fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

pub fn parse_col(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 3 {
        return None;
    }
    let mut n = 0u32;
    for b in s.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1;
    }
    (n <= MAX_COLS).then(|| n - 1)
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Range {
    pub start: Pos,
    pub end: Pos,
}

impl Range {
    pub fn new(a: Pos, b: Pos) -> Self {
        Range {
            start: Pos::new(a.row.min(b.row), a.col.min(b.col)),
            end: Pos::new(a.row.max(b.row), a.col.max(b.col)),
        }
    }
    pub fn cell(p: Pos) -> Self {
        Range { start: p, end: p }
    }
    pub fn contains(&self, p: Pos) -> bool {
        p.row >= self.start.row && p.row <= self.end.row && p.col >= self.start.col && p.col <= self.end.col
    }
    pub fn contains_range(&self, r: &Range) -> bool {
        self.contains(r.start) && self.contains(r.end)
    }
    pub fn intersect(&self, o: &Range) -> Option<Range> {
        let s = Pos::new(self.start.row.max(o.start.row), self.start.col.max(o.start.col));
        let e = Pos::new(self.end.row.min(o.end.row), self.end.col.min(o.end.col));
        (s.row <= e.row && s.col <= e.col).then_some(Range { start: s, end: e })
    }
    pub fn union(&self, o: &Range) -> Range {
        Range {
            start: Pos::new(self.start.row.min(o.start.row), self.start.col.min(o.start.col)),
            end: Pos::new(self.end.row.max(o.end.row), self.end.col.max(o.end.col)),
        }
    }
    pub fn rows(&self) -> u32 {
        self.end.row - self.start.row + 1
    }
    pub fn cols(&self) -> u32 {
        self.end.col - self.start.col + 1
    }
    pub fn count(&self) -> u64 {
        self.rows() as u64 * self.cols() as u64
    }
    pub fn is_cell(&self) -> bool {
        self.start == self.end
    }
    pub fn full_cols(&self) -> bool {
        self.start.row == 0 && self.end.row == MAX_ROWS - 1
    }
    pub fn full_rows(&self) -> bool {
        self.start.col == 0 && self.end.col == MAX_COLS - 1
    }
    pub fn name(&self) -> String {
        if self.is_cell() {
            self.start.name()
        } else if self.full_cols() {
            format!("{}:{}", col_name(self.start.col), col_name(self.end.col))
        } else if self.full_rows() {
            format!("{}:{}", self.start.row + 1, self.end.row + 1)
        } else {
            format!("{}:{}", self.start.name(), self.end.name())
        }
    }
    /// Row-major iteration. Only use on ranges that were clipped first.
    pub fn iter(self) -> impl Iterator<Item = Pos> {
        (self.start.row..=self.end.row)
            .flat_map(move |r| (self.start.col..=self.end.col).map(move |c| Pos::new(r, c)))
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Hash)]
pub enum ErrKind {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    NA,
    Spill,
    Circ,
    Calc,
}

impl ErrKind {
    pub const ALL: [ErrKind; 10] = [
        ErrKind::Null,
        ErrKind::Div0,
        ErrKind::Value,
        ErrKind::Ref,
        ErrKind::Name,
        ErrKind::Num,
        ErrKind::NA,
        ErrKind::Spill,
        ErrKind::Circ,
        ErrKind::Calc,
    ];
    pub fn text(self) -> &'static str {
        match self {
            ErrKind::Null => "#NULL!",
            ErrKind::Div0 => "#DIV/0!",
            ErrKind::Value => "#VALUE!",
            ErrKind::Ref => "#REF!",
            ErrKind::Name => "#NAME?",
            ErrKind::Num => "#NUM!",
            ErrKind::NA => "#N/A",
            ErrKind::Spill => "#SPILL!",
            ErrKind::Circ => "#CIRC!",
            ErrKind::Calc => "#CALC!",
        }
    }
    pub fn explain(self) -> &'static str {
        match self {
            ErrKind::Null => "The two ranges do not intersect.",
            ErrKind::Div0 => "The formula divides by zero or by an empty cell.",
            ErrKind::Value => "A value has the wrong type for this formula.",
            ErrKind::Ref => "The formula refers to a cell that no longer exists.",
            ErrKind::Name => "Unknown function or name. Check the spelling.",
            ErrKind::Num => "The result is not a valid number.",
            ErrKind::NA => "No match was found.",
            ErrKind::Spill => "The result needs more cells, and some of them are not empty.",
            ErrKind::Circ => "The formula depends on its own result.",
            ErrKind::Calc => "The calculation returned an empty array.",
        }
    }
    pub fn parse(s: &str) -> Option<ErrKind> {
        Self::ALL.into_iter().find(|e| e.text().eq_ignore_ascii_case(s))
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Value {
    #[default]
    Empty,
    Num(f64),
    Text(Arc<str>),
    Bool(bool),
    Err(ErrKind),
}

impl Value {
    pub fn text(s: impl AsRef<str>) -> Value {
        Value::Text(Arc::from(s.as_ref()))
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, Value::Empty)
    }
    /// Plain text form, without a number format.
    pub fn plain(&self) -> String {
        match self {
            Value::Empty => String::new(),
            Value::Num(n) => crate::numfmt::plain_number(*n),
            Value::Text(t) => t.to_string(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Value::Err(e) => e.text().into(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Content {
    #[default]
    Empty,
    Value(Value),
    Formula(Arc<Formula>),
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Cell {
    pub content: Content,
    pub style: Option<Arc<Style>>,
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum HAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum VAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

pub type Rgb = [u8; 3];

#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Border {
    pub thick: bool,
    pub color: Rgb,
}

/// Order: top, right, bottom, left.
pub type Borders = [Option<Border>; 4];

#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub wrap: bool,
    /// Font size in tenths of a point.
    pub size: u16,
    pub color: Option<Rgb>,
    pub fill: Option<Rgb>,
    pub h: HAlign,
    pub v: VAlign,
    /// Excel number format code; "General" when unset.
    pub fmt: String,
    pub borders: Borders,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            wrap: false,
            size: 110,
            color: None,
            fill: None,
            h: HAlign::Auto,
            v: VAlign::Middle,
            fmt: "General".into(),
            borders: [None; 4],
        }
    }
}

pub fn default_style() -> &'static Arc<Style> {
    static S: std::sync::OnceLock<Arc<Style>> = std::sync::OnceLock::new();
    S.get_or_init(|| Arc::new(Style::default()))
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ChartKind {
    Column,
    StackedColumn,
    Bar,
    Line,
    Area,
    Scatter,
    Pie,
    Doughnut,
}

impl ChartKind {
    pub const ALL: [(ChartKind, &'static str); 8] = [
        (ChartKind::Column, "Column"),
        (ChartKind::StackedColumn, "Stacked column"),
        (ChartKind::Bar, "Bar"),
        (ChartKind::Line, "Line"),
        (ChartKind::Area, "Area"),
        (ChartKind::Scatter, "Scatter"),
        (ChartKind::Pie, "Pie"),
        (ChartKind::Doughnut, "Doughnut"),
    ];
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    pub name_ref: Option<(SheetId, Pos)>,
    pub cats: Option<(SheetId, Range)>,
    pub vals: (SheetId, Range),
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Chart {
    pub id: u64,
    pub kind: ChartKind,
    pub title: String,
    pub series: Vec<Series>,
    /// Position and size in unzoomed sheet pixels.
    pub x: f64,
    pub y: f64,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Rule {
    Greater(f64),
    Less(f64),
    Between(f64, f64),
    Equal(String),
    Contains(String),
    Duplicate,
    Unique,
    Top(u32),
    Bottom(u32),
    AboveAverage,
    BelowAverage,
    Formula(String),
    Scale(Vec<Rgb>),
    DataBar(Rgb),
}

impl Rule {
    pub fn describe(&self) -> String {
        match self {
            Rule::Greater(a) => format!("Greater than {a}"),
            Rule::Less(a) => format!("Less than {a}"),
            Rule::Between(a, b) => format!("Between {a} and {b}"),
            Rule::Equal(s) => format!("Equal to {s}"),
            Rule::Contains(s) => format!("Contains \"{s}\""),
            Rule::Duplicate => "Duplicate values".into(),
            Rule::Unique => "Unique values".into(),
            Rule::Top(n) => format!("Top {n}"),
            Rule::Bottom(n) => format!("Bottom {n}"),
            Rule::AboveAverage => "Above average".into(),
            Rule::BelowAverage => "Below average".into(),
            Rule::Formula(f) => format!("={f}"),
            Rule::Scale(_) => "Color scale".into(),
            Rule::DataBar(_) => "Data bars".into(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct CondFmt {
    pub range: Range,
    pub rule: Rule,
    pub fill: Option<Rgb>,
    pub color: Option<Rgb>,
    pub bold: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum ValidKind {
    List(Vec<String>),
    ListRange(String),
    Whole(f64, f64),
    Decimal(f64, f64),
    TextLength(u32, u32),
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Validation {
    pub range: Range,
    pub kind: ValidKind,
}

/// A filter over `range` (the first row is the header).
/// `excluded` maps an absolute column to the display texts that are hidden.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Filter {
    pub range: Range,
    pub excluded: BTreeMap<u32, BTreeSet<String>>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Sheet {
    pub id: SheetId,
    pub name: String,
    pub cells: OrdMap<Pos, Cell>,
    pub col_w: OrdMap<u32, f32>,
    pub row_h: OrdMap<u32, f32>,
    pub col_style: OrdMap<u32, Arc<Style>>,
    pub row_style: OrdMap<u32, Arc<Style>>,
    pub hidden_rows: OrdSet<u32>,
    pub hidden_cols: OrdSet<u32>,
    pub filtered_rows: OrdSet<u32>,
    pub filter: Option<Filter>,
    pub merges: Vec<Range>,
    /// Number of frozen (rows, columns).
    pub freeze: (u32, u32),
    pub notes: OrdMap<Pos, Arc<str>>,
    pub charts: Vec<Chart>,
    pub cond: Vec<CondFmt>,
    pub validations: Vec<Validation>,
    pub gridlines: bool,
    pub tab_color: Option<Rgb>,
    /// What the summary table on this sheet was made from.
    pub summary: Option<Arc<crate::ops::Summary>>,
}

impl Sheet {
    pub fn new(id: SheetId, name: impl Into<String>) -> Self {
        Sheet {
            id,
            name: name.into(),
            cells: OrdMap::new(),
            col_w: OrdMap::new(),
            row_h: OrdMap::new(),
            col_style: OrdMap::new(),
            row_style: OrdMap::new(),
            hidden_rows: OrdSet::new(),
            hidden_cols: OrdSet::new(),
            filtered_rows: OrdSet::new(),
            filter: None,
            merges: vec![],
            freeze: (0, 0),
            notes: OrdMap::new(),
            charts: vec![],
            cond: vec![],
            validations: vec![],
            gridlines: true,
            tab_color: None,
            summary: None,
        }
    }

    pub fn content(&self, p: Pos) -> &Content {
        self.cells.get(&p).map_or(&Content::Empty, |c| &c.content)
    }

    pub fn style(&self, p: Pos) -> &Arc<Style> {
        self.cells
            .get(&p)
            .and_then(|c| c.style.as_ref())
            .or_else(|| self.row_style.get(&p.row))
            .or_else(|| self.col_style.get(&p.col))
            .unwrap_or(default_style())
    }

    /// The text a user would edit: a formula with `=`, or the raw value.
    pub fn edit_text(&self, p: Pos) -> String {
        match self.content(p) {
            Content::Empty => String::new(),
            Content::Formula(f) => format!("={}", f.text),
            Content::Value(v) => crate::numfmt::edit_text(v, &self.style(p).fmt),
        }
    }

    pub fn set_content(&mut self, p: Pos, content: Content) {
        let style = self.cells.get(&p).and_then(|c| c.style.clone()).or_else(|| {
            // Materialise an inherited style only where row and column overlap.
            self.row_style.get(&p.row).cloned()
        });
        if content == Content::Empty && style.is_none() {
            self.cells.remove(&p);
        } else {
            self.cells.insert(p, Cell { content, style });
        }
    }

    pub fn set_style(&mut self, p: Pos, style: Arc<Style>) {
        let inherited = self.row_style.contains_key(&p.row) || self.col_style.contains_key(&p.col);
        let content = self.content(p).clone();
        let style = (inherited || *style != **default_style()).then_some(style);
        if content == Content::Empty && style.is_none() {
            self.cells.remove(&p);
        } else {
            self.cells.insert(p, Cell { content, style });
        }
    }

    /// Bottom-right corner of everything that has a cell entry.
    pub fn used(&self) -> Option<Pos> {
        let col = self.cells.get_max()?.0.col;
        // Walk columns via range queries: the last entry in each column gives its last row.
        let mut row = 0;
        let mut c = 0;
        while c <= col {
            match self.cells.get_prev(&Pos::new(u32::MAX, c)) {
                Some((p, _)) if p.col == c => row = row.max(p.row),
                _ => {}
            }
            match self.cells.get_next(&Pos::new(u32::MAX, c)) {
                Some((p, _)) if p.col > c => c = p.col,
                _ => break,
            }
        }
        Some(Pos::new(row, col))
    }

    pub fn clip(&self, r: Range) -> Option<Range> {
        self.used().and_then(|u| r.intersect(&Range::new(Pos::default(), u)))
    }

    /// Entries in `r`, column by column.
    pub fn cells_in(&self, r: Range) -> impl Iterator<Item = (&Pos, &Cell)> {
        let last = self.cells.get_max().map_or(0, |m| m.0.col);
        let end = if self.cells.is_empty() { r.start.col } else { r.end.col.min(last) + 1 };
        (r.start.col..end.max(r.start.col))
            .flat_map(move |c| self.cells.range(Pos::new(r.start.row, c)..=Pos::new(r.end.row, c)))
    }

    pub fn merge_at(&self, p: Pos) -> Option<Range> {
        self.merges.iter().copied().find(|m| m.contains(p))
    }

    pub fn row_height(&self, r: u32) -> f32 {
        if self.hidden_rows.contains(&r) || self.filtered_rows.contains(&r) {
            0.0
        } else {
            self.row_h.get(&r).copied().unwrap_or(DEFAULT_ROW_H)
        }
    }
    pub fn col_width(&self, c: u32) -> f32 {
        if self.hidden_cols.contains(&c) { 0.0 } else { self.col_w.get(&c).copied().unwrap_or(DEFAULT_COL_W) }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    pub names: BTreeMap<String, Arc<Formula>>,
    pub next_id: SheetId,
}

impl Default for Workbook {
    fn default() -> Self {
        Workbook { sheets: vec![Sheet::new(1, "Sheet1")], names: BTreeMap::new(), next_id: 2 }
    }
}

impl Workbook {
    pub fn sheet(&self, id: SheetId) -> Option<&Sheet> {
        self.sheets.iter().find(|s| s.id == id)
    }
    pub fn sheet_mut(&mut self, id: SheetId) -> Option<&mut Sheet> {
        self.sheets.iter_mut().find(|s| s.id == id)
    }
    pub fn sheet_by_name(&self, name: &str) -> Option<&Sheet> {
        self.sheets.iter().find(|s| s.name.to_lowercase() == name.to_lowercase())
    }
    pub fn unique_name(&self, base: &str) -> String {
        if self.sheet_by_name(base).is_none() {
            return base.to_string();
        }
        let stem: String = base.chars().take(26).collect();
        (2..).map(|i| format!("{stem} ({i})")).find(|n| self.sheet_by_name(n).is_none()).unwrap()
    }
    pub fn check_sheet_name(&self, id: SheetId, name: &str) -> Result<(), &'static str> {
        if name.trim().is_empty() {
            Err("Enter a name for the sheet.")
        } else if name.chars().count() > 31 {
            Err("Sheet names can have at most 31 characters.")
        } else if name.contains(['[', ']', ':', '*', '?', '/', '\\']) || name.starts_with('\'') || name.ends_with('\'') {
            Err("Sheet names cannot contain [ ] : * ? / \\ or start or end with an apostrophe.")
        } else if self.sheet_by_name(name).is_some_and(|s| s.id != id) {
            Err("Another sheet already has this name.")
        } else {
            Ok(())
        }
    }
    pub fn add_sheet(&mut self, at: usize) -> SheetId {
        let id = self.next_id;
        self.next_id += 1;
        let name = (1..).map(|i| format!("Sheet{i}")).find(|n| self.sheet_by_name(n).is_none()).unwrap();
        self.sheets.insert(at.min(self.sheets.len()), Sheet::new(id, name));
        id
    }
}
