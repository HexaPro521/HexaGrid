//! Dialog windows.

use super::app::{App, Next, Recovery};
use super::theme::Named;
use super::{charts, theme};
use crate::formula::{self, Ref};
use crate::model::*;
use crate::ops::{self, Axis, FindOpts};
use crate::{functions, numfmt};
use eframe::egui::{self, Button, ComboBox, DragValue, Id, Key, Modal, Pos2, RichText, ScrollArea, TextEdit, Ui, vec2};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Default)]
pub enum Dialog {
    #[default]
    None,
    Message(String),
    Recover(Vec<PathBuf>),
    Unsaved(Next),
    /// The web version asks for the name and type itself.
    Download {
        name: String,
        ext: &'static str,
        then: Option<Next>,
    },
    Lossy {
        items: Vec<String>,
        saving: bool,
    },
    Help,
    Summary { o: ops::Summary, change: bool },
    /// The column, and where to split it.
    Split { range: Range, at: String },
    Goal { goal: String, want: String, change: String, note: String },
    Functions {
        query: String,
    },
    Format {
        code: String,
    },
    Find {
        opts: FindOpts,
        with: String,
        replace: bool,
        note: String,
        focus: bool,
    },
    Filter {
        col: u32,
        at: Pos2,
        all: Vec<String>,
        off: BTreeSet<String>,
        query: String,
    },
    List {
        items: Vec<String>,
    },
    Sort {
        range: Range,
        header: bool,
        keys: Vec<(u32, bool)>,
    },
    Chart {
        id: u64,
        kind: ChartKind,
        title: String,
        range: String,
        before: String,
    },
    Cond(CondForm),
    Valid {
        range: String,
        kind: usize,
        a: String,
        b: String,
    },
    Names {
        name: String,
        target: String,
    },
    Note {
        pos: Pos,
        text: String,
        focus: bool,
    },
    Size {
        axis: Axis,
        px: f32,
    },
}

pub struct CondForm {
    range: String,
    kind: usize,
    a: String,
    b: String,
    look: usize,
    error: String,
}

impl Dialog {
    /// Find stays open beside the sheet, so it does not block it.
    pub fn is_none(&self) -> bool {
        matches!(self, Dialog::None | Dialog::Find { .. })
    }
}

// Opening --------------------------------------------------------------------

pub fn open_list(app: &mut App) {
    let c = app.cursor();
    let s = app.sheet();
    if let Some(v) = s.validations.iter().find(|v| v.range.contains(c)) {
        let items = ops::list_items(&app.wb, &app.eng, s, &v.kind);
        if !items.is_empty() {
            app.dialog = Dialog::List { items };
            return;
        }
    }
    if let Some(f) = s.filter.as_ref().filter(|f| f.range.start.row == c.row && f.range.contains(c)) {
        let _ = f;
        let at = app.cursor_rect.left_bottom();
        open_filter(app, c.col, at);
    }
}

pub fn open_note(app: &mut App) {
    let pos = app.cursor();
    let text = app.sheet().notes.get(&pos).map(|n| n.to_string()).unwrap_or_default();
    app.dialog = Dialog::Note { pos, text, focus: true };
}

pub fn open_functions(app: &mut App) {
    app.dialog = Dialog::Functions { query: String::new() };
}

pub fn open_format(app: &mut App) {
    app.dialog = Dialog::Format { code: app.style().fmt.clone() };
}

pub fn open_find(app: &mut App, replace: bool) {
    let opts = match std::mem::take(&mut app.dialog) {
        Dialog::Find { opts, .. } => opts,
        _ => FindOpts::default(),
    };
    app.dialog = Dialog::Find { opts, with: String::new(), replace, note: String::new(), focus: true };
}

pub fn open_filter(app: &mut App, col: u32, at: Pos2) {
    let s = app.sheet();
    let Some(f) = &s.filter else { return };
    let all = ops::filter_texts(&app.wb, &app.eng, s, f, col).into_iter().collect();
    let off = f.excluded.get(&col).cloned().unwrap_or_default();
    app.dialog = Dialog::Filter { col, at, all, off, query: String::new() };
}

pub fn open_sort(app: &mut App) {
    let (range, header) = app.table();
    if range.rows() < 2 {
        return app.say("Select the rows to sort first.");
    }
    let c = app.cursor().col.clamp(range.start.col, range.end.col);
    app.dialog = Dialog::Sort { range, header, keys: vec![(c, false)] };
}

pub fn open_split(app: &mut App) {
    let r = app.range();
    // One cell means its whole table.
    let r = if r.is_cell() { app.table().0 } else { r };
    let c = app.cursor().col;
    let range = Range { start: Pos::new(r.start.row, c), end: Pos::new(r.end.row, c) };
    let parts = |t: &str| ops::split_preview(&app.wb, &app.eng, app.sheet(), range, t).1;
    let at = [";", ",", "|", "/", " "].into_iter().find(|t| parts(t) > 1).unwrap_or(",");
    app.dialog = Dialog::Split { range, at: at.into() };
}

pub fn open_goal(app: &mut App) {
    app.dialog = Dialog::Goal { goal: app.cursor().name(), want: String::new(), change: String::new(), note: String::new() };
}

pub fn open_summary(app: &mut App) {
    if let Some(o) = &app.sheet().summary {
        app.dialog = Dialog::Summary { o: (**o).clone(), change: true };
        return;
    }
    let (range, header) = app.table();
    if range.rows() < 2 || range.cols() < 2 {
        return app.say("Select a table with titles and at least two columns first.");
    }
    // Usually the first column names things and the last number counts them.
    let row = range.start.row + header as u32;
    let number = |c: &u32| matches!(app.eng.value(&app.wb, app.active, Pos::new(row, *c)), Value::Num(_));
    let value = (range.start.col..=range.end.col).rev().find(number);
    let how = if value.is_some() { ops::Total::Sum } else { ops::Total::Count };
    let value = value.unwrap_or(range.end.col);
    let o = ops::Summary { source: app.active, range, header, by: vec![range.start.col], across: None, values: vec![(value, how)], size: (0, 0) };
    app.dialog = Dialog::Summary { o, change: false };
}

pub fn open_chart(app: &mut App, id: u64) {
    let Some(c) = app.sheet().charts.iter().find(|c| c.id == id) else { return };
    // The block that holds all data of the chart, if it is on one sheet.
    let mut area: Option<(SheetId, Range)> = None;
    let mut one = true;
    for s in &c.series {
        let parts = [Some(s.vals), s.cats, s.name_ref.map(|(i, p)| (i, Range::cell(p)))];
        for (i, r) in parts.into_iter().flatten() {
            area = Some(match area {
                Some((k, a)) => {
                    one &= k == i;
                    (k, a.union(&r))
                }
                None => (i, r),
            });
        }
    }
    let range = area.filter(|_| one).map(|(i, r)| {
        let sheet = app.wb.sheet(i).filter(|_| i != app.active).map(|s| s.name.clone());
        Ref::from_range(r, sheet).print()
    });
    let range = range.unwrap_or_default();
    app.dialog = Dialog::Chart { id, kind: c.kind, title: c.title.clone(), before: range.clone(), range };
}

pub fn open_cond(app: &mut App) {
    app.dialog = Dialog::Cond(CondForm {
        range: app.range().name(),
        kind: 0,
        a: String::new(),
        b: String::new(),
        look: 0,
        error: String::new(),
    });
}

pub fn open_valid(app: &mut App) {
    let r = app.range();
    let old = app.sheet().validations.iter().find(|v| v.range.contains(r.start));
    let (kind, a, b) = match old.map(|v| &v.kind) {
        None => (0, String::new(), String::new()),
        Some(ValidKind::List(l)) => (0, l.join(", "), String::new()),
        Some(ValidKind::ListRange(t)) => (0, format!("={t}"), String::new()),
        Some(ValidKind::Whole(a, b)) => (1, a.to_string(), b.to_string()),
        Some(ValidKind::Decimal(a, b)) => (2, a.to_string(), b.to_string()),
        Some(ValidKind::TextLength(a, b)) => (3, a.to_string(), b.to_string()),
    };
    let range = old.map_or(r, |v| v.range).name();
    app.dialog = Dialog::Valid { range, kind, a, b };
}

pub fn open_names(app: &mut App) {
    let sheet = app.sheet().name.clone();
    let mut r = Ref::from_range(app.range(), Some(sheet));
    for c in [&mut r.a, &mut r.b] {
        (c.abs_col, c.abs_row) = (true, true);
    }
    app.dialog = Dialog::Names { name: String::new(), target: r.print() };
}

pub fn open_size(app: &mut App, axis: Axis) {
    let c = app.cursor();
    let px = if axis == Axis::Row { app.sheet().row_height(c.row) } else { app.sheet().col_width(c.col) };
    app.dialog = Dialog::Size { axis, px };
}

// Showing --------------------------------------------------------------------

enum After {
    Keep,
    Close,
}
use After::{Close, Keep};

fn title(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).font(egui::FontId::new(17.0, theme::family(true, false))));
    ui.add_space(4.0);
}

fn primary(ui: &mut Ui, t: &str) -> egui::Response {
    hexa_ui::primary(ui, &hexa_ui::GRID, t)
}

fn plain(ui: &mut Ui, t: &str) -> bool {
    ui.add(Button::new(t).min_size(vec2(84.0, 28.0))).clicked()
}

fn enter(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Enter))
}

/// OK and Cancel. Returns Some(true) for OK or Enter.
fn buttons(ui: &mut Ui, ok: &str, enabled: bool) -> Option<bool> {
    buttons_named(ui, ok, enabled, "Cancel")
}

fn buttons_named(ui: &mut Ui, ok: &str, enabled: bool, close: &str) -> Option<bool> {
    ui.add_space(8.0);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(enabled, |ui| {
            if primary(ui, ok).clicked() || enabled && enter(ui) {
                out = Some(true);
            }
        });
        if plain(ui, close) {
            out = Some(false);
        }
    });
    out
}

fn swatch(ui: &mut Ui, fill: Option<Rgb>, color: Option<Rgb>, bold: bool, text: &str) {
    let th = theme::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(74.0, 22.0), egui::Sense::hover());
    let back = fill.map_or(th.sheet, theme::rgb);
    ui.painter().rect(r, 3, back, egui::Stroke::new(1.0, th.line), egui::StrokeKind::Inside);
    let font = egui::FontId::new(13.0, theme::family(bold, false));
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, font, theme::readable(color, back, &th));
}

fn parse_range(app: &App, t: &str) -> Option<Range> {
    let r = formula::parse_full_ref(t.trim())?;
    r.sheet.as_ref().is_none_or(|n| app.wb.sheet_by_name(n).is_some_and(|s| s.id == app.active)).then(|| r.range())
}

const RULES: [&str; 15] = [
    "Greater than", "Less than", "Between", "Equal to", "Text contains", "Duplicate values", "Unique values", "Top values",
    "Bottom values", "Above average", "Below average", "Formula is true", "Colour scale", "Colour scale, two-sided", "Data bars",
];
type LookDef = (Option<Rgb>, Option<Rgb>, bool, &'static str);
const LOOKS: [LookDef; 6] = [
    (Some([255, 205, 205]), Some([150, 0, 10]), false, "Red"),
    (Some([255, 236, 160]), Some([120, 80, 0]), false, "Yellow"),
    (Some([200, 238, 208]), Some([0, 95, 30]), false, "Green"),
    (Some([204, 227, 253]), Some([15, 74, 150]), false, "Blue"),
    (None, Some([190, 20, 20]), true, "Red text"),
    (None, None, true, "Bold"),
];

impl CondForm {
    fn rule(&self) -> Result<Rule, String> {
        let num = |t: &str| match numfmt::parse_input(t).0 {
            Value::Num(n) => Ok(n),
            _ => Err("Enter a number.".to_string()),
        };
        let count = || num(&self.a).map(|n| (n as u32).max(1));
        Ok(match self.kind {
            0 => Rule::Greater(num(&self.a)?),
            1 => Rule::Less(num(&self.a)?),
            2 => {
                let (a, b) = (num(&self.a)?, num(&self.b)?);
                Rule::Between(a.min(b), a.max(b))
            }
            3 | 4 if self.a.is_empty() => return Err("Enter the text or number to look for.".into()),
            3 => Rule::Equal(match numfmt::parse_input(&self.a).0 {
                Value::Num(n) => numfmt::plain_number(n),
                _ => self.a.clone(),
            }),
            4 => Rule::Contains(self.a.clone()),
            5 => Rule::Duplicate,
            6 => Rule::Unique,
            7 => Rule::Top(count()?),
            8 => Rule::Bottom(count()?),
            9 => Rule::AboveAverage,
            10 => Rule::BelowAverage,
            11 => {
                let t = self.a.trim().trim_start_matches('=');
                let f = formula::Formula::new(t).map_err(|e| e.msg)?;
                Rule::Formula(f.text.trim_start_matches('=').to_string())
            }
            12 => Rule::Scale(vec![[255, 255, 255], [0x51, 0x9c, 0xed]]),
            13 => Rule::Scale(vec![[0xec, 0x7a, 0x7a], [0xef, 0xef, 0xef], [0x51, 0x9c, 0xed]]),
            _ => Rule::DataBar([0x33, 0x8c, 0xed]),
        })
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let mut d = std::mem::take(&mut app.dialog);
    let after = match &mut d {
        Dialog::None => {
            app.motion.dialog(None, app.now);
            return;
        }
        Dialog::Find { .. } => find(app, ctx, &mut d),
        _ => modal(app, ctx, &mut d),
    };
    // An action may have opened another dialog; that one wins.
    if matches!(app.dialog, Dialog::None) && matches!(after, Keep) {
        app.dialog = d;
    }
}

fn modal(app: &mut App, ctx: &egui::Context, d: &mut Dialog) -> After {
    let id = Id::unique("dialog");
    let kind = match d {
        Dialog::Filter { .. } => 1,
        Dialog::List { .. } => 2,
        Dialog::Message(_) => 3,
        _ => 4,
    };
    let away = 1.0 - app.motion.dialog(Some(kind), app.now);
    let mut m = Modal::new(id).area(Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 14.0 * away)));
    let anchor = match d {
        Dialog::Filter { at, .. } => Some(*at),
        Dialog::List { .. } => Some(app.cursor_rect.left_bottom()),
        _ => None,
    };
    if let Some(at) = anchor {
        let area = egui::Area::new(id.with("at")).kind(egui::UiKind::Modal).order(egui::Order::Foreground).fixed_pos(at - vec2(0.0, 6.0 * away)).constrain(true);
        m = m.area(area).backdrop_color(egui::Color32::TRANSPARENT);
    }
    m = m.frame(egui::Frame::popup(&ctx.global_style()).inner_margin(if anchor.is_some() { 8 } else { 16 }));
    let r = m.show(ctx, |ui| {
        ui.set_max_width(hexa_ui::fit(ui.ctx(), 520.0));
        content(app, ui, d)
    });
    if r.should_close() { Close } else { r.inner }
}

fn content(app: &mut App, ui: &mut Ui, d: &mut Dialog) -> After {
    let th = theme::get(ui.ctx());
    match d {
        Dialog::None | Dialog::Find { .. } => return Close,
        Dialog::Message(t) => {
            ui.set_width(hexa_ui::fit(ui.ctx(), 380.0));
            ui.label(t.as_str());
            ui.add_space(8.0);
            if primary(ui, "OK").clicked() || enter(ui) {
                return Close;
            }
        }
        Dialog::Recover(files) => {
            title(ui, "Recover unsaved work?");
            ui.label("HexaGrid did not close normally last time. These workbooks had unsaved changes:");
            let mut pick = None;
            for (i, f) in files.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("Saved {}", Recovery::time(f).unwrap_or("at an unknown time".into())));
                    if ui.button("Recover").clicked() {
                        pick = Some((i, true));
                    }
                    if ui.button("Delete").clicked() {
                        pick = Some((i, false));
                    }
                });
            }
            if let Some((i, open)) = pick {
                let f = files.remove(i);
                if open {
                    app.recover(&f);
                    return Close;
                }
                Recovery::discard(&f);
                if files.is_empty() {
                    return Close;
                }
            }
            ui.add_space(8.0);
            if plain(ui, "Decide later") {
                return Close;
            }
        }
        Dialog::Unsaved(next) => {
            title(ui, "Save your changes?");
            ui.label("This workbook has changes that are not saved. They are lost if you don't save them.");
            ui.add_space(8.0);
            let next = next.clone();
            let mut done = false;
            ui.horizontal(|ui| {
                if primary(ui, "Save").clicked() || enter(ui) {
                    done = true;
                    if app.save() {
                        app.proceed(next.clone());
                    } else if let Dialog::Download { then, .. } = &mut app.dialog {
                        *then = Some(next.clone());
                    }
                }
                if plain(ui, "Don't save") {
                    done = true;
                    app.proceed(next);
                }
                if plain(ui, "Cancel") {
                    done = true;
                }
            });
            if done {
                return Close;
            }
        }
        Dialog::Download { name, ext, then } => {
            title(ui, "Save to your downloads");
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(TextEdit::singleline(name).desired_width(260.0)).named("File name");
            });
            ui.add_space(4.0);
            for (e, label) in [
                (crate::io::EXT, "HexaGrid workbook (.hexagrid)"),
                ("xlsx", "Excel workbook (.xlsx)"),
                                ("csv", "CSV, current sheet (.csv)"),
                ("tsv", "Tab-separated text, current sheet (.tsv)"),
                ("html", "Web page, current sheet (.html)"),
            ] {
                ui.radio_value(ext, e, label);
            }
            ui.add_space(8.0);
            let mut done = false;
            ui.horizontal(|ui| {
                if primary(ui, "Save").clicked() || enter(ui) {
                    done = true;
                    let n = name.trim();
                    let p = PathBuf::from(format!("{}.{ext}", if n.is_empty() { "Untitled" } else { n }));
                    if app.save_to(&p)
                        && let Some(next) = then.take()
                    {
                        app.proceed(next);
                    }
                }
                done |= plain(ui, "Cancel");
            });
            if done {
                return Close;
            }
        }
        Dialog::Lossy { items, saving } => {
            title(ui, if *saving { "Some content will be lost" } else { "Some content is not supported" });
            ui.label(if *saving {
                "HexaGrid cannot store these parts of the original file. If you save over it, they are gone:"
            } else {
                "The file is open, but HexaGrid cannot show these parts. They stay in the original file as long as you don't save over it:"
            });
            ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                for i in items.iter() {
                    ui.label(format!("•  {i}"));
                }
            });
            ui.add_space(8.0);
            if !*saving {
                if primary(ui, "OK").clicked() || enter(ui) {
                    return Close;
                }
                return Keep;
            }
            let mut done = false;
            ui.horizontal(|ui| {
                if primary(ui, "Save as a new file").clicked() {
                    app.save_as();
                    done = true;
                }
                if plain(ui, "Save over it")
                    && let Some(p) = app.path.clone()
                {
                    app.save_to(&p);
                    done = true;
                }
                done |= plain(ui, "Cancel");
            });
            if done {
                return Close;
            }
        }
        Dialog::Help => {
            title(ui, "Keyboard shortcuts");
            let rows = [
                ("Edit cell", "F2 or type"), ("New line in a cell", "Alt+Enter"), ("Fill the selection", "Ctrl+Enter"),
                ("Switch A1 / $A$1", "F4"), ("Sum", "Alt+="), ("Insert function", "F3"),
                ("Undo / redo", "Ctrl+Z / Ctrl+Y"), ("Fill down / right", "Ctrl+D / Ctrl+R"), ("Find / replace", "Ctrl+F / Ctrl+H"),
                ("Go to a cell or name", "Ctrl+G"), ("Edge of the data", "Ctrl+Arrow"), ("Select the table, then all", "Ctrl+A"),
                ("Select columns / rows", "Ctrl+Space / Shift+Space"), ("Insert / delete lines", "Ctrl++ / Ctrl+-"),
                ("Bold, italic, underline", "Ctrl+B, I, U"), ("Number format", "Ctrl+1"), ("Filter", "Ctrl+Shift+L"),
                ("Open a list or filter", "Alt+Down"), ("Note", "Shift+F2"), ("Today / now", "Ctrl+; / Ctrl+Shift+;"),
                ("Other sheet", "Ctrl+Page Up / Down"), ("Recalculate", "F9"),
            ];
            ui.columns(2, |c| {
                for (i, half) in rows.chunks(11).enumerate() {
                    egui::Grid::new(("keys", i)).num_columns(2).spacing([14.0, 5.0]).show(&mut c[i], |ui| {
                        for (a, b) in half {
                            ui.label(*a);
                            ui.label(RichText::new(theme::keys(b)).color(th.accent));
                            ui.end_row();
                        }
                    });
                }
            });
            ui.add_space(6.0);
            let gpu = if app.graphics.is_empty() { String::new() } else { format!("  ·  {}", app.graphics) };
            ui.label(RichText::new(format!("HexaGrid {}{gpu}", env!("CARGO_PKG_VERSION"))).color(th.muted));
            if primary(ui, "Close").clicked() || enter(ui) {
                return Close;
            }
        }
        Dialog::Functions { query } => {
            title(ui, "Insert function");
            ui.set_width(hexa_ui::fit(ui.ctx(), 500.0));
            let r = ui.add(TextEdit::singleline(query).hint_text("Search by name or purpose").desired_width(f32::INFINITY)).named("Search functions");
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            let q = query.trim().to_lowercase();
            let mut list: Vec<_> = functions::all()
                .iter()
                .filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q) || f.desc.to_lowercase().contains(&q) || f.cat.to_lowercase() == q)
                .collect();
            list.sort_by_key(|f| (!f.name.to_lowercase().starts_with(&q), f.cat, f.name));
            let mut pick = enter(ui).then(|| list.first().map(|f| f.name)).flatten();
            ScrollArea::vertical().max_height(330.0).auto_shrink(false).show(ui, |ui| {
                let mut cat = "";
                for f in &list {
                    if q.is_empty() && f.cat != cat {
                        cat = f.cat;
                        ui.label(RichText::new(cat).color(th.muted));
                    }
                    let t = egui::text::LayoutJob::simple(format!("{}({})", f.name, f.args), egui::FontId::proportional(13.0), th.text, 470.0);
                    if ui.add(Button::new(t).frame(false)).on_hover_text(f.desc).clicked() {
                        pick = Some(f.name);
                    }
                    ui.label(RichText::new(f.desc).size(12.0).color(th.muted));
                }
                if list.is_empty() {
                    ui.label("No function matches.");
                }
            });
            if let Some(n) = pick {
                match &mut app.edit {
                    Some(e) => {
                        if !e.text.starts_with('=') {
                            e.text = "=".into();
                            e.caret = 1;
                        }
                        let at = super::app::byte_at(&e.text, e.caret);
                        e.text.insert_str(at, &format!("{n}("));
                        e.caret += n.len() + 1;
                        e.set_caret = Some(e.caret);
                        e.focus = true;
                        e.point = None;
                    }
                    None => app.begin_edit(Some(&format!("={n}(")), false),
                }
                return Close;
            }
            if plain(ui, "Cancel") {
                return Close;
            }
        }
        Dialog::Format { code } => {
            title(ui, "Number format");
            ui.set_width(hexa_ui::fit(ui.ctx(), 400.0));
            let v = app.eng.value(&app.wb, app.active, app.cursor());
            let v = if v.is_empty() { Value::Num(1234.567) } else { v };
            ui.horizontal(|ui| {
                ui.label("Code");
                ui.add(TextEdit::singleline(code).desired_width(320.0)).named("Format code");
            });
            ui.label(RichText::new(format!("Sample:  {}", numfmt::format(&v, code).text)).color(th.muted));
            ScrollArea::vertical().max_height(240.0).auto_shrink(false).show(ui, |ui| {
                for c in [
                    "General", "0", "0.00", "#,##0", "#,##0.00", "#,##0;[Red]-#,##0", "$#,##0.00", "€#,##0.00", "0%", "0.0%", "0.00E+00",
                    "# ?/?", "yyyy-mm-dd", "d mmm yyyy", "dddd, d mmmm yyyy", "mm/dd/yyyy", "h:mm", "h:mm:ss AM/PM", "[h]:mm:ss",
                    "yyyy-mm-dd h:mm", "@", "0 \"units\"", "00000",
                ] {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(code == c, c).clicked() {
                            *code = c.into();
                        }
                        ui.label(RichText::new(numfmt::format(&v, c).text).color(th.muted));
                    });
                }
            });
            match buttons(ui, "Apply", !code.trim().is_empty()) {
                Some(true) => {
                    let c = code.clone();
                    app.restyle(|_, s| s.fmt = c.clone());
                    return Close;
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Filter { col, all, off, query, .. } => {
            ui.set_width(hexa_ui::fit(ui.ctx(), 230.0));
            let c = *col;
            let mut done = false;
            for (t, desc) in [("Sort A to Z", false), ("Sort Z to A", true)] {
                if ui.add(Button::new(t).frame(false)).clicked()
                    && let Some(f) = app.sheet().filter.clone()
                {
                    app.sort_by(f.range, true, &[(c, desc)]);
                    done = true;
                }
            }
            ui.separator();
            ui.add(TextEdit::singleline(query).hint_text("Search").desired_width(f32::INFINITY)).named("Search");
            let q = query.to_lowercase();
            let list: Vec<&String> = all.iter().filter(|t| q.is_empty() || t.to_lowercase().contains(&q)).collect();
            let mut every = list.iter().all(|t| !off.contains(*t));
            if ui.checkbox(&mut every, "Select all").changed() {
                for t in &list {
                    if every {
                        off.remove(*t);
                    } else {
                        off.insert(t.to_string());
                    }
                }
            }
            ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show_rows(ui, 24.0, list.len(), |ui, rows| {
                for t in &list[rows] {
                    let mut on = !off.contains(*t);
                    let label = if t.is_empty() { "(Blank)" } else { t.as_str() };
                    if ui.checkbox(&mut on, label).changed() {
                        if on {
                            off.remove(*t);
                        } else {
                            off.insert(t.to_string());
                        }
                    }
                }
            });
            let some = all.iter().any(|t| !off.contains(t));
            match buttons(ui, "Apply", some) {
                Some(true) => {
                    // With a search, only the listed values stay.
                    let mut x = off.clone();
                    if !q.is_empty() {
                        x.extend(all.iter().filter(|t| !t.to_lowercase().contains(&q)).cloned());
                    }
                    app.set_filter(c, x);
                    done = true;
                }
                Some(false) => done = true,
                None => {}
            }
            if done {
                return Close;
            }
        }
        Dialog::List { items } => {
            let mut pick = None;
            ui.set_min_width(app.cursor_rect.width().max(120.0));
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for t in items.iter() {
                    if ui.add(Button::new(t.as_str()).frame(false).min_size(vec2(ui.available_width(), 24.0))).clicked() {
                        pick = Some(t.clone());
                    }
                }
            });
            if let Some(t) = pick {
                let c = app.cursor();
                app.on_sheet(|s| ops::enter_lenient(s, c, &t));
                return Close;
            }
        }
        Dialog::Sort { range, header, keys } => {
            title(ui, &format!("Sort {}", range.name()));
            ui.checkbox(header, "The first row has titles");
            let names: Vec<(u32, String)> = (range.start.col..=range.end.col)
                .map(|c| {
                    let t = ops::shown(&app.wb, &app.eng, app.sheet(), Pos::new(range.start.row, c));
                    (c, if *header && !t.is_empty() { t } else { format!("Column {}", col_name(c)) })
                })
                .collect();
            let mut del = None;
            let many = keys.len() > 1;
            for (i, k) in keys.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(if i == 0 { "Sort by" } else { "then by" });
                    let cur = names.iter().find(|n| n.0 == k.0).map(|n| n.1.clone()).unwrap_or_default();
                    ComboBox::from_id_salt(("col", i)).selected_text(cur).width(170.0).show_ui(ui, |ui| {
                        for (c, n) in &names {
                            ui.selectable_value(&mut k.0, *c, n);
                        }
                    }).response.named("Column");
                    ComboBox::from_id_salt(("dir", i)).selected_text(if k.1 { "Z to A" } else { "A to Z" }).width(90.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut k.1, false, "A to Z");
                        ui.selectable_value(&mut k.1, true, "Z to A");
                    }).response.named("Order");
                    if many && ui.button("Remove").clicked() {
                        del = Some(i);
                    }
                });
            }
            if let Some(i) = del {
                keys.remove(i);
            }
            if keys.len() < names.len().min(6)
                && ui.button("Add level").clicked()
                && let Some(n) = names.iter().find(|n| keys.iter().all(|k| k.0 != n.0))
            {
                keys.push((n.0, false));
            }
            match buttons(ui, "Sort", true) {
                Some(true) => {
                    app.sort_by(*range, *header, keys);
                    return Close;
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Split { range, at } => {
            title(ui, &format!("Split {}", range.name()));
            ui.set_width(hexa_ui::fit(ui.ctx(), 380.0));
            ui.horizontal_wrapped(|ui| {
                ui.label("At each");
                for (t, n) in [(",", "Comma"), (";", "Semicolon"), (" ", "Space"), ("-", "Hyphen"), ("/", "Slash")] {
                    if ui.selectable_label(at == t, n).clicked() {
                        *at = t.into();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("or at");
                ui.add(TextEdit::singleline(at).hint_text("Any sign").desired_width(90.0).background_color(ui.visuals().widgets.inactive.bg_fill)).named("Sign to split at");
            });
            ui.add_space(8.0);
            let (some, n) = ops::split_preview(&app.wb, &app.eng, app.sheet(), *range, at);
            if n < 2 {
                ui.label(RichText::new("No text in this column has this sign in it.").weak());
            } else {
                for row in some {
                    ui.add(egui::Label::new(row.join("   |   ")).truncate());
                }
                ui.label(RichText::new(format!("Makes {n} columns. What stands to the right moves aside if needed.")).weak());
            }
            match buttons(ui, "Split", n > 1) {
                Some(true) if app.split(*range, at) => return Close,
                Some(true) => {}
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Goal { goal, want, change, note } => {
            title(ui, "Goal seek");
            ui.set_width(hexa_ui::fit(ui.ctx(), 330.0));
            egui::Grid::new("goal").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                for (t, name, v, hint) in [("The formula in", "Formula cell", &mut *goal, "B4"), ("should give", "Goal", &mut *want, "1000"), ("by changing", "Changing cell", &mut *change, "B1")] {
                    ui.label(t);
                    ui.add(TextEdit::singleline(v).hint_text(hint).desired_width(150.0)).named(name);
                    ui.end_row();
                }
            });
            if !note.is_empty() {
                ui.label(RichText::new(note.as_str()).color(ui.visuals().error_fg_color));
            }
            match buttons(ui, "Find", true) {
                Some(true) => {
                    let cell = |t: &str| crate::formula::parse_cell(t.trim()).map(|c| Pos::new(c.row, c.col)).ok_or(format!("“{}” is not a cell.", t.trim()));
                    let find = || {
                        let (g, c) = (cell(goal)?, cell(change)?);
                        let w = match ops::parse_entry(want.trim())?.0 {
                            Content::Value(Value::Num(n)) => n,
                            _ => return Err("The goal must be a number.".to_string()),
                        };
                        Ok((c, ops::goal_seek(&app.wb, app.active, g, w, c)?))
                    };
                    match find() {
                        Ok((c, x)) => {
                            app.on_sheet(|s| s.set_content(c, Content::Value(Value::Num(x))));
                            app.say(&format!("{} is now {}.", c.name(), numfmt::format(&Value::Num(x), "General").text));
                            return Close;
                        }
                        Err(e) => *note = e,
                    }
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Summary { o, change } => {
            title(ui, &format!("Summary of {}", o.range.name()));
            ui.checkbox(&mut o.header, "The first row has titles");
            let Some(source) = app.wb.sheet(o.source) else { return Close };
            let names: Vec<(u32, String)> = (o.range.start.col..=o.range.end.col)
                .map(|c| {
                    let t = ops::shown(&app.wb, &app.eng, source, Pos::new(o.range.start.row, c));
                    (c, if o.header && !t.is_empty() { t } else { format!("Column {}", col_name(c)) })
                })
                .collect();
            let name = |c: u32| names.iter().find(|n| n.0 == c).map(|n| n.1.clone()).unwrap_or_default();
            const MOST: usize = ops::Summary::MOST;
            // Smaller fields on a phone.
            let (wide, how_wide, half) = if hexa_ui::narrow(ui) { (150.0, 68.0, 76.0) } else { (200.0, 84.0, 108.0) };
            egui::Grid::new("summary").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                let mut gone = None;
                for i in 0..o.by.len() {
                    ui.label(if i == 0 { "A row for each" } else { "and in it each" });
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt(("by", i)).selected_text(name(o.by[i])).width(wide).truncate().show_ui(ui, |ui| {
                            for (c, n) in &names {
                                ui.selectable_value(&mut o.by[i], *c, n);
                            }
                        }).response.named("Rows");
                        if o.by.len() > 1 && ui.button("Remove").clicked() {
                            gone = Some(i);
                        }
                    });
                    ui.end_row();
                }
                if let Some(i) = gone.take() {
                    o.by.remove(i);
                }
                ui.label("");
                let free = names.iter().find(|n| !o.by.contains(&n.0) && o.across != Some(n.0) && !o.values.iter().any(|v| v.0 == n.0));
                if ui.add_enabled(o.by.len() < MOST && names.len() > o.by.len(), Button::new("Add rows")).clicked() {
                    let other = || names.iter().find(|n| !o.by.contains(&n.0));
                    o.by.push(free.or_else(other).map_or(o.by[0], |n| n.0));
                }
                ui.end_row();
                ui.label("A column for each");
                ComboBox::from_id_salt("across").selected_text(o.across.map_or("(none)".into(), name)).width(wide).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(&mut o.across, None, "(none)");
                    for (c, n) in &names {
                        ui.selectable_value(&mut o.across, Some(*c), n);
                    }
                }).response.named("Columns");
                ui.end_row();
                for i in 0..o.values.len() {
                    ui.label(if i == 0 { "Show the" } else { "and the" });
                    ui.horizontal(|ui| {
                        let (col, how) = &mut o.values[i];
                        let text = ops::Total::ALL.iter().find(|t| t.0 == *how).map_or("", |t| t.1);
                        ComboBox::from_id_salt(("how", i)).selected_text(text).width(how_wide).show_ui(ui, |ui| {
                            for (t, n) in ops::Total::ALL {
                                ui.selectable_value(how, t, n);
                            }
                        }).response.named("Calculation");
                        ComboBox::from_id_salt(("value", i)).selected_text(name(*col)).width(half).truncate().show_ui(ui, |ui| {
                            for (c, n) in &names {
                                ui.selectable_value(col, *c, n);
                            }
                        }).response.named("Values");
                        if o.values.len() > 1 && ui.button("Remove").clicked() {
                            gone = Some(i);
                        }
                    });
                    ui.end_row();
                }
                if let Some(i) = gone {
                    o.values.remove(i);
                }
                ui.label("");
                if ui.add_enabled(o.values.len() < MOST, Button::new("Add values")).clicked() {
                    let last = o.values[o.values.len() - 1];
                    // The same numbers in another way.
                    let how = ops::Total::ALL.iter().map(|t| t.0).find(|t| !o.values.contains(&(last.0, *t)));
                    o.values.push((last.0, how.unwrap_or(last.1)));
                }
                ui.end_row();
            });
            let hint = if *change {
                "Data > Update summaries makes it again after the table has changed."
            } else {
                "It goes on a new sheet. Data > Update summaries makes it again after the table has changed."
            };
            ui.label(RichText::new(hint).color(th.muted));
            match buttons(ui, if *change { "Change" } else { "Create" }, true) {
                Some(true) => {
                    app.summarize(o, *change);
                    return Close;
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Chart { id, kind, title: name, range, before } => {
            title(ui, "Chart");
            egui::Grid::new("chart").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Type");
                let cur = ChartKind::ALL.iter().find(|k| k.0 == *kind).map_or("", |k| k.1);
                ComboBox::from_id_salt("kind").selected_text(cur).width(200.0).show_ui(ui, |ui| {
                    for (k, n) in ChartKind::ALL {
                        ui.selectable_value(kind, k, n);
                    }
                }).response.named("Chart type");
                ui.end_row();
                ui.label("Title");
                ui.add(TextEdit::singleline(name).desired_width(260.0)).named("Chart title");
                ui.end_row();
                ui.label("Data");
                ui.add(TextEdit::singleline(range).desired_width(260.0).hint_text("A1:C10")).named("Chart data");
                ui.end_row();
            });
            ui.label(RichText::new("Titles in the first row and labels in the first column are found automatically.").color(th.muted));
            match buttons(ui, "Apply", true) {
                Some(true) => {
                    let mut series = None;
                    if range.trim() != before.as_str() {
                        let r = formula::parse_full_ref(range.trim());
                        let sheet = r.as_ref().and_then(|r| match &r.sheet {
                            Some(n) => app.wb.sheet_by_name(n).map(|s| s.id),
                            None => Some(app.active),
                        });
                        match (r, sheet) {
                            (Some(r), Some(s)) => {
                                series = Some(charts::series_from(&app.wb, &app.eng, s, r.range(), *kind == ChartKind::Scatter));
                            }
                            _ => {
                                app.say("The data must be a range such as A1:C10.");
                                return Keep;
                            }
                        }
                    }
                    app.on_sheet(|s| {
                        if let Some(c) = s.charts.iter_mut().find(|c| c.id == *id) {
                            (c.kind, c.title) = (*kind, name.clone());
                            if let Some(n) = series {
                                c.series = n;
                            }
                        }
                    });
                    return Close;
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Cond(f) => return cond(app, ui, f),
        Dialog::Valid { range, kind, a, b } => {
            title(ui, "Data validation");
            const KINDS: [&str; 4] = ["List", "Whole number", "Number", "Text length"];
            egui::Grid::new("valid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Cells");
                ui.add(TextEdit::singleline(range).desired_width(260.0)).named("Cells");
                ui.end_row();
                ui.label("Allow");
                ComboBox::from_id_salt("allow").selected_text(KINDS[*kind]).width(200.0).show_ui(ui, |ui| {
                    for (i, k) in KINDS.iter().enumerate() {
                        ui.selectable_value(kind, i, *k);
                    }
                }).response.named("Allow");
                ui.end_row();
                if *kind == 0 {
                    ui.label("Items");
                    ui.add(TextEdit::singleline(a).desired_width(260.0).hint_text("Yes, No, Maybe   or   =A1:A9")).named("Items");
                } else {
                    ui.label("From / to");
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(a).desired_width(120.0)).named("From");
                        ui.add(TextEdit::singleline(b).desired_width(120.0)).named("To");
                    });
                }
                ui.end_row();
            });
            let r = parse_range(app, range);
            let num = |t: &str| t.trim().parse::<f64>().ok();
            let made = match (*kind, num(a), num(b)) {
                (0, ..) => match a.trim().strip_prefix('=') {
                    Some(t) => formula::parse_full_ref(t).map(|r| ValidKind::ListRange(r.print())),
                    None => {
                        let l: Vec<String> = a.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
                        (!l.is_empty()).then_some(ValidKind::List(l))
                    }
                },
                (1, Some(a), Some(b)) => Some(ValidKind::Whole(a.min(b), a.max(b))),
                (2, Some(a), Some(b)) => Some(ValidKind::Decimal(a.min(b), a.max(b))),
                (3, Some(a), Some(b)) => Some(ValidKind::TextLength(a.min(b) as u32, a.max(b) as u32)),
                _ => None,
            };
            let mut remove = false;
            if let Some(r) = r
                && app.sheet().validations.iter().any(|v| v.range.intersect(&r).is_some())
            {
                remove = ui.button("Remove validation from these cells").clicked();
            }
            let res = buttons(ui, "Apply", r.is_some() && made.is_some());
            if remove || res == Some(true) {
                let r = r.unwrap();
                app.on_sheet(|s| {
                    s.validations.retain(|v| v.range.intersect(&r).is_none());
                    if let (false, Some(kind)) = (remove, made) {
                        s.validations.push(Validation { range: r, kind });
                    }
                });
                return Close;
            }
            if res == Some(false) {
                return Close;
            }
        }
        Dialog::Names { name, target } => {
            title(ui, "Names");
            let mut del = None;
            let mut goto = None;
            if app.wb.names.is_empty() {
                ui.label(RichText::new("No names yet. A name stands for a range or formula, such as TAX_RATE.").color(th.muted));
            }
            egui::Grid::new("names").num_columns(3).spacing([14.0, 6.0]).show(ui, |ui| {
                for (n, f) in app.wb.names.iter() {
                    if ui.link(n.as_str()).clicked() {
                        goto = Some(n.clone());
                    }
                    ui.label(f.text.as_ref() as &str);
                    if ui.small_button("Delete").clicked() {
                        del = Some(n.clone());
                    }
                    ui.end_row();
                }
            });
            if let Some(n) = goto {
                app.go_to(&n);
                return Close;
            }
            if let Some(n) = del {
                app.change(|wb, _| {
                    wb.names.remove(&n);
                    Ok(())
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(name).hint_text("Name").desired_width(130.0)).named("Name");
                ui.add(TextEdit::singleline(target).hint_text("Range or formula").desired_width(200.0)).named("Range or formula");
            });
            match buttons_named(ui, "Add", !name.trim().is_empty() && !target.trim().is_empty(), "Close") {
                Some(true) => {
                    if app.define_name(name.trim(), target.trim()) {
                        name.clear();
                    }
                }
                Some(false) => return Close,
                None => {}
            }
        }
        Dialog::Note { pos, text, focus } => {
            title(ui, &format!("Note for {}", pos.name()));
            let r = ui.add(TextEdit::multiline(text).desired_rows(5).desired_width(340.0)).named("Note text");
            if std::mem::take(focus) {
                r.request_focus();
            }
            ui.add_space(8.0);
            let mut done = false;
            ui.horizontal(|ui| {
                let save = primary(ui, "Save").clicked();
                let del = app.sheet().notes.contains_key(pos) && plain(ui, "Delete note");
                if save || del {
                    let (p, t) = (*pos, text.trim().to_string());
                    app.on_sheet(|s| {
                        if del || t.is_empty() {
                            s.notes.remove(&p);
                        } else {
                            s.notes.insert(p, t.into());
                        }
                    });
                    done = true;
                }
                done |= plain(ui, "Cancel");
            });
            if done {
                return Close;
            }
        }
        Dialog::Size { axis, px } => {
            let row = *axis == Axis::Row;
            title(ui, if row { "Row height" } else { "Column width" });
            ui.add(DragValue::new(px).range(4.0..=1000.0).suffix(" px").fixed_decimals(0)).named("Size");
            match buttons(ui, "Apply", true) {
                Some(true) => {
                    let (r, v) = (app.range(), px.round());
                    if row && r.rows() > 100_000 || !row && r.cols() == MAX_COLS {
                        app.say("Select fewer lines first.");
                        return Close;
                    }
                    app.on_sheet(|s| {
                        if row {
                            (r.start.row..=r.end.row).for_each(|i| { s.row_h.insert(i, v); });
                        } else {
                            (r.start.col..=r.end.col).for_each(|i| { s.col_w.insert(i, v); });
                        }
                    });
                    return Close;
                }
                Some(false) => return Close,
                None => {}
            }
        }
    }
    Keep
}

fn cond(app: &mut App, ui: &mut Ui, f: &mut CondForm) -> After {
    title(ui, "Conditional formatting");
    ui.set_width(hexa_ui::fit(ui.ctx(), 470.0));
    let th = theme::get(ui.ctx());
    let (mut del, mut up) = (None, None);
    let rules = app.sheet().cond.clone();
    ScrollArea::vertical().max_height(170.0).show(ui, |ui| {
        for (i, c) in rules.iter().enumerate() {
            ui.horizontal(|ui| {
                let (fill, color) = match &c.rule {
                    Rule::Scale(v) => (v.last().copied(), None),
                    Rule::DataBar(c) => (Some(*c), None),
                    _ => (c.fill, c.color),
                };
                swatch(ui, fill, color, c.bold, "123");
                ui.add(egui::Label::new(format!("{}  {}", c.range.name(), c.rule.describe())).truncate());
                if i > 0 && ui.small_button("Up").clicked() {
                    up = Some(i);
                }
                if ui.small_button("Delete").clicked() {
                    del = Some(i);
                }
            });
        }
    });
    if let Some(i) = del {
        app.on_sheet(|s| drop(s.cond.remove(i)));
    }
    if let Some(i) = up {
        app.on_sheet(|s| s.cond.swap(i, i - 1));
    }
    if !rules.is_empty() {
        ui.separator();
    }
    egui::Grid::new("cond").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Cells");
        ui.add(TextEdit::singleline(&mut f.range).desired_width(220.0)).named("Cells");
        ui.end_row();
        ui.label("Rule");
        ComboBox::from_id_salt("rule").selected_text(RULES[f.kind]).width(220.0).height(420.0).show_ui(ui, |ui| {
            for (i, r) in RULES.iter().enumerate() {
                ui.selectable_value(&mut f.kind, i, *r);
            }
        }).response.named("Rule");
        ui.end_row();
        let hint = match f.kind {
            0..=2 => "Number",
            3 | 4 => "Text or number",
            7 | 8 => "How many",
            11 => "=$B1>100, written for the first cell",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label("Value");
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut f.a).hint_text(hint).desired_width(if f.kind == 2 { 104.0 } else { 220.0 })).named("Value");
                if f.kind == 2 {
                    ui.add(TextEdit::singleline(&mut f.b).hint_text(hint).desired_width(104.0)).named("Second value");
                }
            });
            ui.end_row();
        }
        if f.kind < 12 {
            ui.label("Look");
            ComboBox::from_id_salt("look").selected_text(LOOKS[f.look].3).width(220.0).show_ui(ui, |ui| {
                for (i, l) in LOOKS.iter().enumerate() {
                    ui.horizontal(|ui| {
                        swatch(ui, l.0, l.1, l.2, "123");
                        ui.selectable_value(&mut f.look, i, l.3);
                    });
                }
            }).response.named("Look");
            ui.end_row();
        }
    });
    if !f.error.is_empty() {
        ui.colored_label(if th.dark { th.accent } else { egui::Color32::from_rgb(180, 20, 20) }, &f.error);
    }
    ui.add_space(8.0);
    let mut done = false;
    ui.horizontal(|ui| {
        if primary(ui, "Add rule").clicked() || enter(ui) {
            match (parse_range(app, &f.range), f.rule()) {
                (None, _) => f.error = "Enter a range such as A1:A20.".into(),
                (_, Err(e)) => f.error = e,
                (Some(range), Ok(rule)) => {
                    let l = if f.kind < 12 { LOOKS[f.look] } else { (None, None, false, "") };
                    // The newest rule comes first.
                    app.on_sheet(|s| s.cond.insert(0, CondFmt { range, rule, fill: l.0, color: l.1, bold: l.2 }));
                    f.error.clear();
                    f.a.clear();
                    f.b.clear();
                }
            }
        }
        done = plain(ui, "Close");
    });
    if done { Close } else { Keep }
}

fn find(app: &mut App, ctx: &egui::Context, d: &mut Dialog) -> After {
    let Dialog::Find { opts, with, replace, note, focus } = d else { return Close };
    let mut open = true;
    let mut close = false;
    let area = ctx.content_rect();
    let win = egui::Window::new(if *replace { "Find and replace" } else { "Find" })
        .id(Id::unique("find"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(egui::pos2(area.max.x - 400.0, area.min.y + 160.0));
    win.show(ctx, |ui| {
        ui.set_width(hexa_ui::fit(ui.ctx(), 340.0));
        let r = ui.add(TextEdit::singleline(&mut opts.text).id(Id::unique("find_text")).hint_text("Find").desired_width(f32::INFINITY)).named("Find");
        if std::mem::take(focus) {
            r.request_focus();
        }
        if r.changed() {
            note.clear();
        }
        let entered = r.lost_focus() && enter(ui);
        if *replace {
            ui.add(TextEdit::singleline(with).hint_text("Replace with").desired_width(f32::INFINITY)).named("Replace with");
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut opts.case, "Match case");
            ui.checkbox(&mut opts.whole, "Whole cell");
            ui.checkbox(&mut opts.formulas, "In formulas");
            ui.checkbox(&mut opts.all_sheets, "All sheets");
        });
        let mut go = 0;
        let (mut one, mut all) = (false, false);
        ui.horizontal(|ui| {
            if primary(ui, "Next").clicked() || entered {
                go = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
            }
            if ui.button("Previous").clicked() {
                go = -1;
            }
            if *replace {
                one = ui.button("Replace").clicked();
                all = ui.button("Replace all").clicked();
            } else if ui.button("Replace…").clicked() {
                *replace = true;
            }
        });
        if entered {
            r.request_focus();
        }
        if !note.is_empty() {
            ui.label(note.as_str());
        }
        close = ui.input(|i| i.key_pressed(Key::Escape));
        if opts.text.is_empty() || go == 0 && !one && !all {
            return;
        }
        if !app.commit() {
            return;
        }
        let o = FindOpts { text: opts.text.clone(), case: opts.case, whole: opts.whole, formulas: opts.formulas || one || all, all_sheets: opts.all_sheets };
        let hits = ops::find_all(&app.wb, &app.eng, app.active, &o);
        if all {
            let w = with.clone();
            let n = app.change(|wb, _| {
                let n = hits.iter().filter(|(id, p)| wb.sheet_mut(*id).is_some_and(|s| ops::replace_in(s, *p, &o, &w))).count();
                if n == 0 { Err(String::new()) } else { Ok(n) }
            });
            *note = match n {
                None => "Nothing to replace.".into(),
                Some(1) => "Replaced in 1 cell.".into(),
                Some(n) => format!("Replaced in {n} cells."),
            };
            return;
        }
        let here = (app.active, app.cursor());
        if one && hits.contains(&here) {
            let w = with.clone();
            app.on_sheet(|s| ops::replace_in(s, here.1, &o, &w));
            go = 1;
        } else if one {
            go = 1;
        }
        if hits.is_empty() {
            *note = "No match found.".into();
            return;
        }
        // Reading order: by sheet, row, then column.
        let rank = |k: &(SheetId, Pos)| (app.wb.sheets.iter().position(|s| s.id == k.0), k.1.row, k.1.col);
        let mut hits = hits;
        hits.sort_by_key(rank);
        let cur = rank(&here);
        let i = if go > 0 {
            hits.iter().position(|h| rank(h) > cur).unwrap_or(0)
        } else {
            hits.iter().rposition(|h| rank(h) < cur).unwrap_or(hits.len() - 1)
        };
        *note = format!("{} of {}", i + 1, hits.len());
        let (id, p) = hits[i];
        app.activate(id);
        app.select(p);
    });
    if open && !close { Keep } else { Close }
}
