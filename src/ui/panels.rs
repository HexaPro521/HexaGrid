//! Menus, toolbar, formula bar, sheet tabs and status bar.

use super::app::{App, Borders2, Dir, Next};
use super::dialogs::{self, Dialog};
use super::theme::{self, Named, icon};
use super::{editor, grid};
use crate::model::*;
use crate::ops::{self, Axis, PasteMode};
use crate::{formula, numfmt};
use eframe::egui::{self, Button, ComboBox, FontId, Id, Key, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2};

fn item(ui: &mut Ui, text: &str, keys: &str) -> bool {
    ui.add(Button::new(text).shortcut_text(theme::keys(keys))).clicked()
}

fn check(ui: &mut Ui, on: bool, text: &str) -> bool {
    ui.add(Button::new(text).selected(on)).clicked()
}

fn paste(ui: &Ui) {
    #[cfg(target_arch = "wasm32")]
    super::web::paste(ui.ctx());
    #[cfg(not(target_arch = "wasm32"))]
    ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
}

fn copy(app: &mut App, ui: &Ui, cut: bool) {
    if let Some(t) = app.copy(cut) {
        ui.ctx().copy_text(t);
    }
}

pub fn menu(app: &mut App, ui: &mut Ui) {
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| {
            ui.set_min_width(230.0);
            if item(ui, "New", "Ctrl+N") {
                app.guard(Next::New);
            }
            ui.menu_button("New from", |ui| {
                for (i, (n, _)) in crate::templates::ALL.iter().enumerate() {
                    if ui.button(*n).clicked() {
                        app.guard(Next::Template(i));
                    }
                }
            });
            if item(ui, "Open…", "Ctrl+O") {
                app.guard(Next::Open(None));
            }
            // A web page cannot open files again by itself, or close its tab.
            let web = cfg!(target_arch = "wasm32");
            let recent = app.settings.recent.clone();
            ui.add_enabled_ui(!recent.is_empty() && !web, |ui| {
                ui.menu_button("Open recent", |ui| {
                    for p in &recent {
                        let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        if ui.button(n).on_hover_text(p.display().to_string()).clicked() {
                            app.guard(Next::Open(Some(p.clone())));
                        }
                    }
                    ui.separator();
                    if ui.button("Clear this list").clicked() {
                        app.settings.recent.clear();
                        app.save_settings();
                    }
                });
            });
            ui.separator();
            if item(ui, "Save", "Ctrl+S") {
                app.save();
            }
            if item(ui, "Save as…", "Ctrl+Shift+S") {
                app.save_as();
            }
            ui.menu_button("Separator in CSV files", |ui| {
                for (s, name) in crate::io::SEPARATORS {
                    if ui.radio(app.separator() == s, name).clicked() {
                        app.set_separator(s);
                        app.say(format!("CSV files are saved with this between the values: {}", name.to_lowercase()));
                    }
                }
            });
            if item(ui, "Print…", "Ctrl+P") {
                let ctx = ui.ctx().clone();
                app.print(&ctx);
            }
            if !web {
                ui.separator();
            }
            if !web && item(ui, "Exit", "Alt+F4") {
                app.guard(Next::Quit);
            }
        });
        ui.menu_button("Edit", |ui| {
            ui.set_min_width(220.0);
            ui.add_enabled_ui(!app.undo.is_empty(), |ui| {
                if item(ui, "Undo", "Ctrl+Z") {
                    app.do_undo();
                }
            });
            ui.add_enabled_ui(!app.redo.is_empty(), |ui| {
                if item(ui, "Redo", "Ctrl+Y") {
                    app.do_redo();
                }
            });
            ui.separator();
            clipboard_items(app, ui);
            ui.separator();
            if item(ui, "Fill down", "Ctrl+D") {
                app.fill_dir(Dir::Down);
            }
            if item(ui, "Fill right", "Ctrl+R") {
                app.fill_dir(Dir::Right);
            }
            clear_items(app, ui);
            ui.separator();
            if item(ui, "Find…", "Ctrl+F") {
                dialogs::open_find(app, false);
            }
            if item(ui, "Replace…", "Ctrl+H") {
                dialogs::open_find(app, true);
            }
        });
        ui.menu_button("View", |ui| {
            ui.set_min_width(200.0);
            let g = app.sheet().gridlines;
            if check(ui, g, "Gridlines") {
                app.on_sheet(|s| s.gridlines = !g);
            }
            ui.separator();
            let f = app.sheet().freeze;
            if check(ui, f == (1, 0), "Freeze top row") {
                app.freeze(1, 0);
            }
            if check(ui, f == (0, 1), "Freeze first column") {
                app.freeze(0, 1);
            }
            if ui.button("Freeze above and left of the cell").clicked() {
                let c = app.cursor();
                if app.cache.rows.pos(c.row) > 500.0 || app.cache.cols.pos(c.col) > 700.0 {
                    app.say("That would freeze more than fits on the screen.");
                } else {
                    app.freeze(c.row, c.col);
                }
            }
            ui.add_enabled_ui(f != (0, 0), |ui| {
                if ui.button("Unfreeze").clicked() {
                    app.freeze(0, 0);
                }
            });
            ui.separator();
            for (n, v) in [("Windows theme", None), ("Light theme", Some(false)), ("Dark theme", Some(true))] {
                if check(ui, app.settings.dark == v, n) {
                    app.settings.dark = v;
                    app.save_settings();
                }
            }
            ui.separator();
            let on = app.animated();
            if check(ui, on, "Animations") {
                app.settings.motion = Some(!on);
                app.save_settings();
            }
        });
        ui.menu_button("Insert", |ui| {
            ui.set_min_width(210.0);
            line_items(app, ui, true);
            if ui.button("Sheet").clicked() {
                app.add_sheet();
            }
            ui.separator();
            ui.menu_button("Chart", |ui| chart_items(app, ui));
            if item(ui, "Function…", "F3") {
                dialogs::open_functions(app);
            }
            if item(ui, "Note…", "Shift+F2") {
                dialogs::open_note(app);
            }
            if ui.button("Names…").clicked() {
                dialogs::open_names(app);
            }
        });
        ui.menu_button("Format", |ui| {
            ui.set_min_width(220.0);
            if item(ui, "Number format…", "Ctrl+1") {
                dialogs::open_format(app);
            }
            if ui.button("Conditional formatting…").clicked() {
                dialogs::open_cond(app);
            }
            ui.separator();
            if item(ui, "Strikethrough", "Ctrl+5") {
                app.toggle(|s| &mut s.strike);
            }
            if ui.button("Merge or split cells").clicked() {
                app.merge();
            }
            ui.separator();
            size_items(app, ui, Axis::Row);
            size_items(app, ui, Axis::Col);
            if ui.button("Fit column width").clicked() {
                let (r, ctx) = (app.range(), ui.ctx().clone());
                grid::fit_cols(app, &ctx, r);
            }
        });
        ui.menu_button("Data", |ui| {
            ui.set_min_width(210.0);
            sort_items(app, ui);
            ui.separator();
            let on = app.sheet().filter.is_some();
            if ui.add(Button::new("Filter").selected(on).shortcut_text(theme::keys("Ctrl+Shift+L"))).clicked() {
                app.toggle_filter();
            }
            let change = app.sheet().summary.is_some();
            if ui.button(if change { "Change summary…" } else { "Summary table…" }).clicked() {
                dialogs::open_summary(app);
            }
            let any = app.wb.sheets.iter().any(|s| s.summary.is_some());
            if ui.add_enabled(any, Button::new("Update summaries")).clicked() {
                app.update_summaries();
            }
            if ui.button("Goal seek…").on_hover_text("Finds the number that makes a formula give a result").clicked() {
                dialogs::open_goal(app);
            }
            if ui.button("Data validation…").clicked() {
                dialogs::open_valid(app);
            }
            if ui.button("Split a column…").on_hover_text("Such as first and last names, or a date and a time").clicked() {
                dialogs::open_split(app);
            }
            if ui.button("Remove duplicate rows").clicked() {
                app.dedupe();
            }
            ui.separator();
            if item(ui, "Recalculate", "F9") {
                app.eng.recalc_volatile(&app.wb);
            }
        });
        ui.menu_button("Help", |ui| {
            if item(ui, "Keyboard shortcuts", "F1") {
                app.dialog = Dialog::Help;
            }
        });
    });
}

fn clipboard_items(app: &mut App, ui: &mut Ui) {
    if item(ui, "Cut", "Ctrl+X") {
        copy(app, ui, true);
    }
    if item(ui, "Copy", "Ctrl+C") {
        copy(app, ui, false);
    }
    if item(ui, "Paste", "Ctrl+V") {
        paste(ui);
    }
    ui.add_enabled_ui(app.clip.as_ref().is_some_and(|c| !c.cut), |ui| {
        ui.menu_button("Paste special", |ui| {
            for (n, m) in [
                ("Values only", PasteMode::Values),
                ("Formulas only", PasteMode::Formulas),
                ("Formats only", PasteMode::Formats),
                ("Transposed", PasteMode::Transpose),
            ] {
                if ui.button(n).clicked() {
                    app.paste_clip(m);
                }
            }
        });
    });
}

fn clear_items(app: &mut App, ui: &mut Ui) {
    ui.menu_button("Clear", |ui| {
        if item(ui, "Contents", "Del") {
            app.clear(true, false);
        }
        if ui.button("Formats").clicked() {
            app.clear(false, true);
        }
        if ui.button("Everything").clicked() {
            app.clear(true, true);
        }
    });
}

fn line_items(app: &mut App, ui: &mut Ui, insert: bool) {
    let r = app.range();
    let (rows, cols) = (if r.rows() == 1 { "row" } else { "rows" }, if r.cols() == 1 { "column" } else { "columns" });
    if insert {
        for (t, a, after) in [
            (format!("Insert {rows} above"), Axis::Row, false),
            (format!("Insert {rows} below"), Axis::Row, true),
            (format!("Insert {cols} left"), Axis::Col, false),
            (format!("Insert {cols} right"), Axis::Col, true),
        ] {
            let whole = if a == Axis::Row { r.full_cols() } else { r.full_rows() };
            if !whole && ui.button(t).clicked() {
                app.lines(a, true, after);
            }
        }
    } else {
        if !r.full_cols() && ui.button(format!("Delete {rows}")).clicked() {
            app.lines(Axis::Row, false, false);
        }
        if !r.full_rows() && ui.button(format!("Delete {cols}")).clicked() {
            app.lines(Axis::Col, false, false);
        }
    }
}

fn size_items(app: &mut App, ui: &mut Ui, axis: Axis) {
    let row = axis == Axis::Row;
    ui.menu_button(if row { "Rows" } else { "Columns" }, |ui| {
        if ui.button(if row { "Height…" } else { "Width…" }).clicked() {
            dialogs::open_size(app, axis);
        }
        if ui.button("Hide").clicked() {
            app.hide(axis, true);
        }
        if ui.button("Show hidden").clicked() {
            app.hide(axis, false);
        }
    });
}

fn sort_items(app: &mut App, ui: &mut Ui) {
    if ui.button("Sort A to Z").clicked() {
        app.sort(false);
    }
    if ui.button("Sort Z to A").clicked() {
        app.sort(true);
    }
    if ui.button("Sort by several columns…").clicked() {
        dialogs::open_sort(app);
    }
}

fn chart_items(app: &mut App, ui: &mut Ui) {
    for (k, n) in ChartKind::ALL {
        if ui.button(n).clicked() {
            app.add_chart(k);
        }
    }
}

pub fn cell_menu(app: &mut App, ui: &mut Ui) {
    ui.set_min_width(210.0);
    if let Some(id) = app.chart {
        if ui.button("Edit chart…").clicked() {
            dialogs::open_chart(app, id);
        }
        if item(ui, "Delete chart", "Del") {
            app.delete_chart();
        }
        return;
    }
    clipboard_items(app, ui);
    ui.separator();
    ui.menu_button("Insert", |ui| line_items(app, ui, true));
    ui.menu_button("Delete", |ui| line_items(app, ui, false));
    clear_items(app, ui);
    let r = app.range();
    if r.full_rows() {
        size_items(app, ui, Axis::Row);
    }
    if r.full_cols() {
        size_items(app, ui, Axis::Col);
    }
    ui.separator();
    sort_items(app, ui);
    ui.separator();
    if item(ui, "Number format…", "Ctrl+1") {
        dialogs::open_format(app);
    }
    let has = app.sheet().notes.contains_key(&app.cursor());
    if item(ui, if has { "Edit note…" } else { "Add note…" }, "Shift+F2") {
        dialogs::open_note(app);
    }
}

// Toolbar --------------------------------------------------------------------

fn tool(ui: &mut Ui, code: char, tip: &str, on: bool) -> bool {
    let tip = &theme::keys(tip);
    let b = Button::new(icon(code)).selected(on).frame_when_inactive(on).min_size(vec2(27.0, 28.0));
    let r = ui.add(b).on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    r.clicked()
}

/// A button whose picture is drawn from lines in a 16 by 16 box.
fn drawn(ui: &mut Ui, tip: &str, on: bool, lines: &[[f32; 4]]) -> egui::Response {
    let th = theme::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(27.0, 28.0), Sense::click());
    let st = ui.style().interact_selectable(&resp, on);
    if on || resp.hovered() {
        ui.painter().rect_filled(r, 4, if on { th.header_on } else { st.weak_bg_fill });
    }
    let o = r.center() - vec2(8.0, 8.0);
    for l in lines {
        ui.painter().line_segment([o + vec2(l[0], l[1]), o + vec2(l[2], l[3])], Stroke::new(1.3, th.text));
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip)
}

const PALETTE: [[Rgb; 8]; 5] = [
    [[0, 0, 0], [70, 70, 70], [110, 110, 110], [150, 150, 150], [190, 190, 190], [217, 217, 217], [239, 239, 239], [255, 255, 255]],
    [[192, 40, 40], [214, 96, 20], [178, 128, 0], [30, 125, 50], [0, 122, 110], [27, 100, 190], [95, 65, 200], [180, 45, 110]],
    [[236, 70, 71], [244, 114, 48], [242, 166, 0], [10, 172, 35], [0, 184, 148], [51, 140, 237], [152, 135, 239], [238, 127, 172]],
    [[250, 170, 170], [252, 195, 160], [255, 220, 130], [165, 222, 172], [150, 225, 210], [157, 200, 247], [205, 197, 250], [248, 195, 216]],
    [[255, 226, 226], [255, 234, 220], [255, 243, 206], [222, 244, 226], [214, 244, 238], [221, 236, 253], [236, 232, 254], [253, 232, 240]],
];

/// Shows the colours. The outer option tells whether something was chosen.
fn palette(ui: &mut Ui, none: &str, last: Rgb) -> Option<Option<Rgb>> {
    let mut out = None;
    if ui.button(none).clicked() {
        out = Some(None);
    }
    ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
    for row in PALETTE {
        ui.horizontal(|ui| {
            for c in row {
                let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                let w = if resp.hovered() { 2.0 } else { 1.0 };
                let edge = theme::get(ui.ctx());
                ui.painter().rect(r, 3, theme::rgb(c), Stroke::new(w, if resp.hovered() { edge.accent } else { edge.line }), StrokeKind::Inside);
                if resp.clicked() {
                    out = Some(Some(c));
                    ui.close();
                }
            }
        });
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let id = Id::unique("hex_color");
        let mut t = ui.data(|d| d.get_temp::<String>(id)).unwrap_or(format!("{:02X}{:02X}{:02X}", last[0], last[1], last[2]));
        ui.label("#");
        let r = ui.add(TextEdit::singleline(&mut t).desired_width(70.0).char_limit(6)).named("Colour code");
        let ok = u32::from_str_radix(&t, 16).ok().filter(|_| t.len() == 6);
        if ui.add_enabled(ok.is_some(), Button::new("Use")).clicked() || r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            if let Some(n) = ok {
                out = Some(Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]));
                ui.close();
            }
        }
        ui.data_mut(|d| d.insert_temp(id, t));
    });
    out
}

/// A colour button with the last colour, and a menu with all colours.
fn color_tool(ui: &mut Ui, code: char, tip: &str, none: &str, last: Rgb) -> Option<Option<Rgb>> {
    let mut out = None;
    ui.spacing_mut().item_spacing.x = 0.0;
    let b = Button::new(icon(code)).frame_when_inactive(false).min_size(vec2(25.0, 28.0));
    let r = ui.add(b).on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let bar = Rect::from_min_max(pos2(r.rect.min.x + 5.0, r.rect.max.y - 5.0), r.rect.max - vec2(5.0, 2.0));
    ui.painter().rect_filled(bar, 1, theme::rgb(last));
    if r.clicked() {
        out = Some(Some(last));
    }
    let a = ui.add(Button::new(icon('\u{E70D}').size(8.0)).frame_when_inactive(false).min_size(vec2(12.0, 28.0)));
    let cfg = egui::PopupCloseBehavior::CloseOnClickOutside;
    let p = egui::Popup::menu(&a).id(Id::unique(("colors", tip))).close_behavior(cfg).show(|ui| palette(ui, none, last));
    if let Some(p) = p
        && p.inner.is_some()
    {
        egui::Popup::close_all(ui.ctx());
        out = p.inner;
    }
    ui.spacing_mut().item_spacing.x = 1.0;
    out
}

pub const FORMATS: [(&str, &str); 10] = [
    ("General", "General"),
    ("Number", "#,##0.00"),
    ("Whole number", "#,##0"),
    ("Currency", "$#,##0.00"),
    ("Percent", "0.00%"),
    ("Date", "yyyy-mm-dd"),
    ("Time", "h:mm:ss"),
    ("Date and time", "yyyy-mm-dd h:mm"),
    ("Scientific", "0.00E+00"),
    ("Text", "@"),
];

/// With `wrap` in as many lines as it needs, otherwise in one that can be swiped.
pub fn toolbar(app: &mut App, ui: &mut Ui, wrap: bool) {
    let add = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing = vec2(1.0, 2.0);
        let sep = |ui: &mut Ui| {
            let (r, _) = ui.allocate_exact_size(vec2(7.0, 28.0), Sense::hover());
            let c = theme::get(ui.ctx()).line;
            ui.painter().vline(r.center().x, r.min.y + 5.0..=r.max.y - 5.0, Stroke::new(1.0, c));
        };
        if tool(ui, '\u{E838}', "Open (Ctrl+O)", false) {
            app.guard(Next::Open(None));
        }
        if tool(ui, '\u{E74E}', "Save (Ctrl+S)", false) {
            app.save();
        }
        if tool(ui, '\u{E749}', "Print (Ctrl+P)", false) {
            let c = ui.ctx().clone();
            app.print(&c);
        }
        sep(ui);
        ui.add_enabled_ui(!app.undo.is_empty(), |ui| {
            if tool(ui, '\u{E7A7}', "Undo (Ctrl+Z)", false) {
                app.do_undo();
            }
        });
        ui.add_enabled_ui(!app.redo.is_empty(), |ui| {
            if tool(ui, '\u{E7A6}', "Redo (Ctrl+Y)", false) {
                app.do_redo();
            }
        });
        sep(ui);
        if tool(ui, '\u{E8C6}', "Cut (Ctrl+X)", false) {
            copy(app, ui, true);
        }
        if tool(ui, '\u{E8C8}', "Copy (Ctrl+C)", false) {
            copy(app, ui, false);
        }
        if tool(ui, '\u{E77F}', "Paste (Ctrl+V)", false) {
            paste(ui);
        }
        if tool(ui, '\u{E771}', "Copy format to the next cells you click", app.painter.is_some()) {
            app.painter = if app.painter.is_some() { None } else { Some(app.style()) };
        }
        sep(ui);
        let st = app.style();
        ComboBox::from_id_salt("size").selected_text(numfmt::general(st.size as f64 / 10.0)).width(52.0).height(400.0).show_ui(ui, |ui| {
            for n in [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48, 72u16] {
                if ui.selectable_label(st.size == n * 10, n.to_string()).clicked() {
                    app.restyle(|_, s| s.size = n * 10);
                }
            }
        }).response.named("Font size");
        if tool(ui, '\u{E8DD}', "Bold (Ctrl+B)", st.bold) {
            app.toggle(|s| &mut s.bold);
        }
        if tool(ui, '\u{E8DB}', "Italic (Ctrl+I)", st.italic) {
            app.toggle(|s| &mut s.italic);
        }
        if tool(ui, '\u{E8DC}', "Underline (Ctrl+U)", st.underline) {
            app.toggle(|s| &mut s.underline);
        }
        if let Some(c) = color_tool(ui, '\u{E8D3}', "Text colour", "Automatic", app.last_color) {
            app.last_color = c.unwrap_or(app.last_color);
            app.restyle(|_, s| s.color = c);
        }
        if let Some(c) = color_tool(ui, '\u{E7E6}', "Fill colour", "No fill", app.last_fill) {
            app.last_fill = c.unwrap_or(app.last_fill);
            app.restyle(|_, s| s.fill = c);
        }
        let b = [[1.5, 1.5, 14.5, 1.5], [14.5, 1.5, 14.5, 14.5], [14.5, 14.5, 1.5, 14.5], [1.5, 14.5, 1.5, 1.5], [8.0, 1.5, 8.0, 14.5], [1.5, 8.0, 14.5, 8.0]];
        let r = drawn(ui, "Borders", false, &b);
        egui::Popup::menu(&r).show(|ui| {
            for (n, k) in [
                ("All borders", Borders2::All),
                ("Outside borders", Borders2::Outer),
                ("Thick outside border", Borders2::Thick),
                ("Top border", Borders2::Top),
                ("Bottom border", Borders2::Bottom),
                ("No borders", Borders2::None),
            ] {
                if ui.button(n).clicked() {
                    app.borders(k, [0, 0, 0]);
                }
            }
        });
        sep(ui);
        for (c, tip, h) in [('\u{E8E4}', "Align left", HAlign::Left), ('\u{E8E3}', "Centre", HAlign::Center), ('\u{E8E2}', "Align right", HAlign::Right)] {
            let on = st.h == h;
            if tool(ui, c, tip, on) {
                app.restyle(|_, s| s.h = if on { HAlign::Auto } else { h });
            }
        }
        for (tip, v, y) in [("Align to the top", VAlign::Top, 1.5), ("Align to the middle", VAlign::Middle, 8.0), ("Align to the bottom", VAlign::Bottom, 14.5)] {
            let t = if y < 5.0 { 5.0 } else if y > 10.0 { 7.5 } else { 4.5 };
            let mut l = vec![[2.0, y, 14.0, y]];
            if v != VAlign::Middle {
                l.extend([[5.0, t, 11.0, t], [5.0, t + 3.5, 11.0, t + 3.5]]);
            } else {
                l.extend([[5.0, t, 11.0, t], [5.0, 11.5, 11.0, 11.5]]);
            }
            if drawn(ui, tip, st.v == v, &l).clicked() {
                app.restyle(|_, s| s.v = v);
            }
        }
        let l = [[1.5, 3.0, 14.5, 3.0], [1.5, 8.0, 12.0, 8.0], [12.0, 8.0, 14.0, 10.0], [14.0, 10.0, 12.0, 12.5], [12.0, 12.5, 7.0, 12.5], [7.0, 12.5, 9.0, 10.5], [7.0, 12.5, 9.0, 14.5], [1.5, 12.5, 4.0, 12.5]];
        if drawn(ui, "Wrap text", st.wrap, &l).clicked() {
            app.toggle(|s| &mut s.wrap);
        }
        let l = [[1.5, 3.0, 14.5, 3.0], [14.5, 3.0, 14.5, 13.0], [14.5, 13.0, 1.5, 13.0], [1.5, 13.0, 1.5, 3.0], [3.5, 8.0, 7.0, 8.0], [5.5, 6.5, 7.0, 8.0], [5.5, 9.5, 7.0, 8.0], [9.0, 8.0, 12.5, 8.0], [10.5, 6.5, 9.0, 8.0], [10.5, 9.5, 9.0, 8.0]];
        let merged = app.sheet().merge_at(app.cursor()).is_some();
        if drawn(ui, "Merge or split cells", merged, &l).clicked() {
            app.merge();
        }
        sep(ui);
        let cur = FORMATS.iter().find(|f| f.1.eq_ignore_ascii_case(&st.fmt)).map_or("Custom", |f| f.0);
        ComboBox::from_id_salt("format").selected_text(cur).width(100.0).height(400.0).show_ui(ui, |ui| {
            for (n, f) in FORMATS {
                if ui.selectable_label(cur == n, n).clicked() {
                    app.restyle(|_, s| s.fmt = f.to_string());
                }
            }
            if ui.button("More…").clicked() {
                dialogs::open_format(app);
            }
        }).response.named("Number format");
        for (t, tip, f) in [("$", "Currency", "$#,##0.00"), ("%", "Percent", "0%"), (",", "Thousands separator", "#,##0.00")] {
            if ui.add(Button::new(RichText::new(t).size(15.0)).frame_when_inactive(false).min_size(vec2(25.0, 28.0))).on_hover_text(tip).clicked() {
                app.restyle(|_, s| s.fmt = f.to_string());
            }
        }
        for (t, tip, d) in [(".0←", "Fewer decimals", -1), (".00→", "More decimals", 1)] {
            if ui.add(Button::new(RichText::new(t).size(12.0)).frame_when_inactive(false).min_size(vec2(25.0, 28.0))).on_hover_text(tip).clicked() {
                app.decimals(d);
            }
        }
        sep(ui);
        let r = ui.add(Button::new(RichText::new("Σ").size(17.0)).frame_when_inactive(false).min_size(vec2(27.0, 28.0))).on_hover_text(theme::keys("Totals (Alt+= for a sum)"));
        egui::Popup::menu(&r).show(|ui| {
            for (n, f) in [("Sum", "SUM"), ("Average", "AVERAGE"), ("Count", "COUNT"), ("Highest", "MAX"), ("Lowest", "MIN")] {
                if ui.button(n).clicked() {
                    app.autosum(f);
                }
            }
        });
        let l = [[1.5, 14.5, 14.5, 14.5], [4.0, 14.5, 4.0, 8.0], [8.0, 14.5, 8.0, 2.0], [12.0, 14.5, 12.0, 5.0]];
        let r = drawn(ui, "Insert chart", false, &l);
        egui::Popup::menu(&r).show(|ui| chart_items(app, ui));
        if tool(ui, '\u{E8CB}', "Sort…", false) {
            dialogs::open_sort(app);
        }
        if tool(ui, '\u{E71C}', "Filter (Ctrl+Shift+L)", app.sheet().filter.is_some()) {
            app.toggle_filter();
        }
        if tool(ui, '\u{E721}', "Find (Ctrl+F)", false) {
            dialogs::open_find(app, false);
        }
    };
    if wrap { ui.horizontal_wrapped(add).inner } else { ui.horizontal(add).inner }
}

// Formula bar ----------------------------------------------------------------

const BAR_FONT: f32 = 14.0;

fn bar_text(app: &App) -> String {
    app.edit.as_ref().map_or_else(|| app.sheet().edit_text(app.cursor()), |e| e.text.clone())
}

pub fn formula_height(app: &App, ui: &Ui) -> f32 {
    let w = (ui.available_width() - 230.0).max(100.0);
    let t: String = bar_text(app).chars().take(4000).collect();
    let g = ui.fonts_mut(|f| f.layout(t, FontId::proportional(BAR_FONT), egui::Color32::BLACK, w));
    (g.size().y + 14.0).clamp(33.0, 200.0)
}

pub fn formula_bar(app: &mut App, ui: &mut Ui) {
    let th = theme::get(ui.ctx());
    let full = ui.available_rect_before_wrap();
    let line = Stroke::new(1.0, th.line);
    let font = FontId::proportional(BAR_FONT);
    // Name box
    let r = Rect::from_min_size(full.min + vec2(6.0, 3.0), vec2(120.0, 26.0));
    let id = Id::unique("name_box");
    let sel = app.range();
    let shown = {
        let own = app.sheet().name.clone();
        let named = app.wb.names.iter().find(|(_, f)| {
            formula::parse_full_ref(&f.text).is_some_and(|x| x.range() == sel && x.sheet.as_ref().is_none_or(|n| n.eq_ignore_ascii_case(&own)))
        });
        named.map_or_else(
            || if sel.is_cell() || app.sheet().merge_at(sel.start) == Some(sel) { app.cursor().name() } else { sel.name() },
            |n| n.0.clone(),
        )
    };
    let mut t = app.name_box.clone().unwrap_or(shown);
    ui.painter().rect(r, 4, th.sheet, line, StrokeKind::Inside);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(r.min + vec2(8.0, 3.0), r.max - vec2(8.0, 1.0))));
    let resp = child.add(TextEdit::singleline(&mut t).id(id).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(font.clone()).desired_width(104.0)).named("Name box");
    if resp.gained_focus() {
        let mut st = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let end = egui::text::CCursor::new(t.chars().count());
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
        st.store(ui.ctx(), id);
    }
    if resp.has_focus() {
        app.name_box = Some(t);
    } else if let Some(t) = app.name_box.take()
        && resp.lost_focus()
        && ui.input(|i| i.key_pressed(Key::Enter))
        && app.commit()
    {
        app.go_to(&t);
    }
    // Buttons
    let slot = |i: f32| Rect::from_min_size(pos2(r.max.x + 6.0 + i * 28.0, r.min.y), vec2(27.0, 26.0));
    if app.edit.is_some() {
        for (i, c, tip, ok) in [(0.0, '\u{E711}', "Cancel (Esc)", false), (1.0, '\u{E73E}', "Enter", true)] {
            if ui.put(slot(i), Button::new(icon(c).size(12.0)).frame_when_inactive(false)).on_hover_text(tip).clicked() {
                if ok {
                    app.commit();
                } else {
                    app.cancel_edit();
                }
            }
        }
    }
    let fx = RichText::new("fx").font(FontId::new(15.0, theme::family(false, true)));
    if ui.put(slot(2.0), Button::new(fx).frame_when_inactive(false)).on_hover_text("Insert function (F3)").clicked() {
        dialogs::open_functions(app);
    }
    // Text
    let r = Rect::from_min_max(pos2(slot(3.0).min.x, r.min.y), full.max - vec2(8.0, 4.0));
    ui.painter().rect(r, 4, th.sheet, line, StrokeKind::Inside);
    let inner = Rect::from_min_max(r.min + vec2(8.0, 3.0), r.max - vec2(8.0, 1.0));
    if app.edit.is_none() {
        let resp = ui.interact(r, Id::unique("bar_text"), Sense::click()).on_hover_cursor(egui::CursorIcon::Text);
        let g = ui.fonts_mut(|f| f.layout(bar_text(app).chars().take(4000).collect(), font.clone(), th.text, inner.width()));
        ui.painter_at(inner).galley(inner.min, g.clone(), th.text);
        if resp.clicked() {
            app.begin_edit(None, true);
            if let (Some(e), Some(p)) = (&mut app.edit, resp.interact_pointer_pos()) {
                e.caret = g.cursor_from_pos(p - inner.min).index.0;
                e.set_caret = Some(e.caret);
            }
        }
        return;
    }
    editor::field(app, ui, inner, true, font, true);
    if app.edit.as_ref().is_some_and(|e| e.in_bar) {
        let c = ui.ctx().clone();
        editor::help(app, &c, r);
    }
}

// Sheet tabs and status ------------------------------------------------------

pub fn tabs(app: &mut App, ui: &mut Ui) {
    let th = theme::get(ui.ctx());
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if tool(ui, '\u{E710}', "Add sheet", false) && app.commit() {
            app.add_sheet();
        }
        egui::ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                let list: Vec<_> = app.wb.sheets.iter().map(|s| (s.id, s.name.clone(), s.tab_color)).collect();
                let mut rects = vec![];
                let mut dropped = None;
                let mut mark = None;
                for (id, name, color) in list {
                    let on = id == app.active;
                    if app.rename.as_ref().is_some_and(|r| r.0 == id) {
                        let (_, mut t) = app.rename.take().unwrap();
                        let fid = Id::unique("rename");
                        let r = ui.add(TextEdit::singleline(&mut t).id(fid).desired_width(110.0)).named("Sheet name");
                        if r.lost_focus() {
                            if !ui.input(|i| i.key_pressed(Key::Escape)) {
                                app.rename_sheet(id, &t);
                            }
                        } else {
                            if !r.has_focus() {
                                r.request_focus();
                            }
                            app.rename = Some((id, t));
                        }
                        rects.push(r.rect);
                        continue;
                    }
                    let f = FontId::new(13.0, theme::family(on, false));
                    let g = ui.painter().layout_no_wrap(name.clone(), f, if on { th.text } else { th.muted });
                    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 26.0, 26.0), Sense::click_and_drag());
                    if on || resp.hovered() {
                        ui.painter().rect_filled(r, 4, if on { th.sheet } else { th.grid });
                    }
                    ui.painter().galley(r.center() - g.size() / 2.0, g, th.text);
                    let c = color.map_or(th.accent, theme::rgb);
                    if on {
                        mark = Some((r, c));
                    } else if color.is_some() {
                        ui.painter().rect_filled(Rect::from_min_max(pos2(r.min.x + 6.0, r.max.y - 3.0), pos2(r.max.x - 6.0, r.max.y - 1.0)), 1, c);
                    }
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, &name));
                    if resp.clicked() || resp.secondary_clicked() {
                        app.activate(id);
                    }
                    if resp.double_clicked() && app.commit() {
                        app.rename = Some((id, name.clone()));
                    }
                    if resp.drag_stopped() {
                        dropped = resp.interact_pointer_pos().map(|p| (id, p.x));
                    }
                    if resp.dragged()
                        && let Some(p) = resp.interact_pointer_pos()
                    {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        ui.painter().vline(p.x, r.y_range(), Stroke::new(2.0, th.accent));
                    }
                    resp.context_menu(|ui| tab_menu(app, ui, id, &name));
                    rects.push(r);
                }
                // The line under the open sheet slides to the next one.
                if let Some((r, c)) = mark {
                    let (o, t) = (ui.min_rect().min.x, if app.motion.on { 0.14 } else { 0.0 });
                    let slide = |id, v| ui.ctx().animate_value_with_time(Id::unique(id), v, t);
                    let (a, b) = (slide("tab_from", r.min.x - o + 6.0) + o, slide("tab_to", r.max.x - o - 6.0) + o);
                    ui.painter().rect_filled(Rect::from_min_max(pos2(a, r.max.y - 3.0), pos2(b, r.max.y - 1.0)), 1, c);
                }
                if let Some((id, x)) = dropped {
                    let to = rects.iter().filter(|r| r.center().x < x).count();
                    let from = app.wb.sheets.iter().position(|s| s.id == id).unwrap_or(0);
                    move_sheet(app, from, if to > from { to - 1 } else { to });
                }
            });
        });
    });
}

fn move_sheet(app: &mut App, from: usize, to: usize) {
    if from != to && to < app.wb.sheets.len() {
        app.change(|wb, _| {
            let s = wb.sheets.remove(from);
            wb.sheets.insert(to, s);
            Ok(())
        });
    }
}

fn tab_menu(app: &mut App, ui: &mut Ui, id: SheetId, name: &str) {
    if ui.button("Rename").clicked() && app.commit() {
        app.rename = Some((id, name.to_string()));
    }
    if ui.button("Duplicate").clicked()
        && app.commit()
        && let Some(n) = app.change(|wb, _| ops::duplicate_sheet(wb, id).ok_or(String::new()))
    {
        app.active = n;
    }
    let i = app.wb.sheets.iter().position(|s| s.id == id).unwrap_or(0);
    ui.add_enabled_ui(i > 0, |ui| {
        if ui.button("Move left").clicked() {
            move_sheet(app, i, i - 1);
        }
    });
    ui.add_enabled_ui(i + 1 < app.wb.sheets.len(), |ui| {
        if ui.button("Move right").clicked() {
            move_sheet(app, i, i + 1);
        }
    });
    ui.menu_button("Tab colour", |ui| {
        if let Some(c) = palette(ui, "None", [51, 140, 237]) {
            app.on_sheet(|s| s.tab_color = c);
        }
    });
    ui.separator();
    ui.add_enabled_ui(app.wb.sheets.len() > 1, |ui| {
        if ui.button("Delete").clicked() && app.commit() {
            app.delete_sheet(id);
        }
    });
}

pub fn status(app: &mut App, ui: &mut Ui) {
    let th = theme::get(ui.ctx());
    let key = (app.active, app.rev, app.eng.generation, app.ranges());
    if app.stats.as_ref().is_none_or(|s| s.0 != key) {
        app.stats = Some((key, app.compute_stats()));
    }
    let stats = app.stats.as_ref().and_then(|s| s.1);
    ui.horizontal_centered(|ui| {
        let small = |t: String| RichText::new(t).size(12.5);
        // A phone has room for one message or the sum.
        let narrow = hexa_ui::narrow(ui.ctx());
        let seen = app.toast.as_ref().map(|t| t.1).map_or(1.0, |end| app.motion.toast(app.now, end, super::app::TOAST_TIME));
        let left = match (&app.toast, &app.edit) {
            (Some((t, _)), _) => small(t.clone()).color(th.text.gamma_multiply(seen)),
            (_, Some(e)) => small(if app.can_point() { "Select cells or keep typing" } else if e.quick { "Enter" } else { "Edit" }.into()).color(th.muted),
            _ if app.painter.is_some() => small("Click a cell to apply the copied format. Esc cancels.".into()).color(th.text),
            _ if app.ants => small(theme::keys("Select where to paste, then press Enter or Ctrl+V.")).color(th.muted),
            _ => small(if narrow { "" } else { "Ready" }.into()).color(th.muted),
        };
        ui.label(left);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let z = |app: &mut App, d: f32| app.zoom = ((app.zoom * 10.0 + d).round() / 10.0).clamp(0.4, 4.0);
            if tool(ui, '\u{E710}', "Zoom in", false) {
                z(app, 1.0);
            }
            if ui.add(Button::new(small(format!("{:.0}%", app.zoom * 100.0))).frame(false).min_size(vec2(44.0, 24.0))).on_hover_text(theme::keys("Back to 100% (Ctrl+0)")).clicked() {
                app.zoom = 1.0;
            }
            if tool(ui, '\u{E738}', "Zoom out", false) {
                z(app, -1.0);
            }
            if let Some((sum, n, filled, lo, hi)) = stats.filter(|_| !narrow || app.toast.is_none()) {
                ui.add_space(12.0);
                let fmt = app.style().fmt.clone();
                let f = |v: f64| {
                    let v = (v * 1e10).round() / 1e10;
                    numfmt::format(&Value::Num(v), if fmt == "@" { "General" } else { &fmt }).text
                };
                let mut t = vec![format!("Count {filled}")];
                if n > 0 && narrow {
                    t = vec![format!("Sum {}", f(sum))];
                } else if n > 0 {
                    t.insert(0, format!("Average {}", f(sum / n as f64)));
                    t.insert(0, format!("Sum {}", f(sum)));
                    t.push(format!("Min {}", f(lo)));
                    t.push(format!("Max {}", f(hi)));
                }
                ui.label(small(t.join("     ")));
            }
        });
    });
}
