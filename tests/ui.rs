//! Drives the real interface without a window. Set SHOTS=1 to store pictures in target/shots.

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use hexagrid::model::*;
use hexagrid::ops;
use hexagrid::ui::app::App;
use hexagrid::ui::{Gui, dialogs};

type H = Harness<'static, Option<Gui>>;
const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

fn start(dark: bool) -> H {
    start_at(dark, 0.25)
}

/// `step`: seconds that pass with each picture.
fn start_at(dark: bool, step: f32) -> H {
    let mut app = App::new(None);
    app.settings.dark = Some(dark);
    app.settings.motion = Some(true);
    let mut app = Some(app);
    let mut b = Harness::builder().with_size(vec2(1280.0, 800.0)).with_step_dt(step);
    if std::env::var_os("SHOTS").is_some() {
        b = b.wgpu();
    }
    let mut h = b.build_ui_state(
        move |ui, g: &mut Option<Gui>| g.get_or_insert_with(|| Gui::new(ui.ctx(), app.take().unwrap())).show(ui),
        None,
    );
    h.run_steps(4);
    h
}

fn range(t: &str) -> Range {
    hexagrid::formula::parse_full_ref(t).unwrap().range()
}

fn pos(t: &str) -> Pos {
    range(t).start
}

fn app(h: &mut H) -> &mut App {
    &mut h.state_mut().as_mut().unwrap().app
}

fn shot(h: &mut H, name: &str) {
    h.run_steps(3);
    if std::env::var_os("SHOTS").is_some() {
        std::fs::create_dir_all("target/shots").unwrap();
        h.render().unwrap().save(format!("target/shots/{name}.png")).unwrap();
    }
}

fn key(h: &mut H, m: Modifiers, k: Key) {
    h.key_press_modifiers(m, k);
    h.run_steps(2);
}

fn typed(h: &mut H, t: &str) {
    for c in t.chars() {
        h.event(Event::Text(c.to_string()));
        h.step();
    }
    h.step();
}

fn finger(h: &mut H, phase: egui::TouchPhase, p: Pos2) {
    let pressed = phase == egui::TouchPhase::Start;
    h.event(Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(1), phase, pos: p, force: None });
    match phase {
        egui::TouchPhase::Move => h.event(Event::PointerMoved(p)),
        _ => {
            h.event(Event::PointerMoved(p));
            h.event(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: NONE });
        }
    }
    h.step();
}

#[test]
fn phone() {
    use egui::TouchPhase::*;
    let mut h = start(true);
    h.set_size(vec2(390.0, 800.0));
    h.run_steps(4);
    shot(&mut h, "phone");
    // A finger scrolls and leaves the selection alone.
    let (a, b) = (pos2(200.0, 600.0), pos2(200.0, 300.0));
    finger(&mut h, Start, a);
    for i in 1..=6 {
        finger(&mut h, Move, a + (b - a) * i as f32 / 6.0);
    }
    finger(&mut h, End, b);
    assert!((app(&mut h).view().scroll.1 - 300.0).abs() < 60.0, "{:?}", app(&mut h).view().scroll);
    assert_eq!(app(&mut h).cursor(), Pos::default());
    // A tap selects, and moving on from there selects more.
    let c = pos2(150.0, 400.0);
    finger(&mut h, Start, c);
    finger(&mut h, End, c);
    let first = app(&mut h).cursor();
    assert_ne!(first, Pos::default());
    h.run_steps(8);
    finger(&mut h, Start, c);
    finger(&mut h, Move, c + vec2(0.0, 40.0));
    finger(&mut h, Move, c + vec2(0.0, 80.0));
    finger(&mut h, End, c + vec2(0.0, 80.0));
    assert!(app(&mut h).range().end.row > first.row + 1);
    shot(&mut h, "phone-range");
}

fn button(h: &mut H, p: Pos2, pressed: bool, m: Modifiers) {
    h.event(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: m });
    h.step();
}

fn click(h: &mut H, p: Pos2) {
    h.event(Event::PointerMoved(p));
    h.step();
    button(h, p, true, NONE);
    button(h, p, false, NONE);
    h.step();
    // Keeps two clicks from becoming a double click.
    h.run_steps(30);
}

fn drag(h: &mut H, a: Pos2, b: Pos2) {
    h.event(Event::PointerMoved(a));
    h.step();
    button(h, a, true, NONE);
    for i in 1..=5 {
        h.event(Event::PointerMoved(a.lerp(b, i as f32 / 5.0)));
        h.step();
    }
    button(h, b, false, NONE);
    h.run_steps(30);
}

/// Screen position of a cell's centre, for an unscrolled sheet with default sizes.
fn at(h: &mut H, cell: &str) -> Pos2 {
    let p = pos(cell);
    let a = app(h);
    let (o, c) = (a.cursor_rect, a.cursor());
    let x = a.cache.cols.pos(p.col) - a.cache.cols.pos(c.col) + a.cache.cols.size(p.col) / 2.0;
    let y = a.cache.rows.pos(p.row) - a.cache.rows.pos(c.row) + a.cache.rows.size(p.row) / 2.0;
    pos2(o.min.x + x as f32 * a.zoom, o.min.y + y as f32 * a.zoom)
}

fn text(h: &mut H, cell: &str) -> String {
    let a = app(h);
    ops::shown(&a.wb, &a.eng, a.sheet(), pos(cell))
}

fn raw(h: &mut H, cell: &str) -> String {
    app(h).sheet().edit_text(pos(cell))
}

fn go(h: &mut H, r: &str) {
    app(h).go_to(r);
    h.run_steps(2);
}

fn put(h: &mut H, cells: &[(&str, &str)]) {
    app(h).on_sheet(|s| cells.iter().for_each(|(p, t)| ops::enter_lenient(s, pos(p), t)));
    h.run_steps(2);
}

fn table(h: &mut H) {
    app(h).paste_text("Region\tQ1\tQ2\tQ3\tTotal\nNorth\t1200\t1350\t1100\t=SUM(B2:D2)\nSouth\t980\t1010\t1430\t=SUM(B3:D3)\nEast\t1500\t1420\t1610\t=SUM(B4:D4)\nWest\t760\t890\t1020\t=SUM(B5:D5)\n");
    h.run_steps(2);
}

#[test]
fn typing_moving_and_undo() {
    let mut h = start(false);
    typed(&mut h, "12");
    key(&mut h, NONE, Key::Enter);
    typed(&mut h, "30");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(text(&mut h, "A1"), "12");
    typed(&mut h, "=sum(a1:a2");
    key(&mut h, NONE, Key::Tab);
    assert_eq!(raw(&mut h, "A3"), "=SUM(A1:A2)");
    assert_eq!(text(&mut h, "A3"), "42");
    assert_eq!(app(&mut h).cursor().name(), "B3");
    key(&mut h, CTRL, Key::Z);
    assert_eq!(text(&mut h, "A3"), "");
    key(&mut h, CTRL, Key::Y);
    assert_eq!(text(&mut h, "A3"), "42");
    go(&mut h, "A1");
    key(&mut h, NONE, Key::Delete);
    assert_eq!(text(&mut h, "A3"), "30");
    // Escape leaves the old content.
    typed(&mut h, "zzz");
    key(&mut h, NONE, Key::Escape);
    assert_eq!(raw(&mut h, "A1"), "");
    // F2 edits the existing content at its end.
    go(&mut h, "A2");
    key(&mut h, NONE, Key::F2);
    typed(&mut h, "5");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(text(&mut h, "A2"), "305");
}

#[test]
fn text_and_enter_in_one_frame() {
    let mut h = start(false);
    for t in ["4", "7"] {
        h.event(Event::Text(t.into()));
    }
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(text(&mut h, "A1"), "47");
    typed(&mut h, "x");
    h.event(Event::Text("y".into()));
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(text(&mut h, "A2"), "xy");
}

#[test]
fn pointing_builds_references() {
    let mut h = start(false);
    table(&mut h);
    go(&mut h, "G2");
    typed(&mut h, "=");
    let p = at(&mut h, "B2");
    click(&mut h, p);
    typed(&mut h, "+");
    let p = at(&mut h, "C2");
    click(&mut h, p);
    key(&mut h, NONE, Key::F4);
    typed(&mut h, "+su");
    key(&mut h, NONE, Key::Tab);
    let (a, b) = (at(&mut h, "B3"), at(&mut h, "D4"));
    drag(&mut h, a, b);
    shot(&mut h, "point");
    typed(&mut h, ")");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(raw(&mut h, "G2"), "=B2+$C$2+SUM(B3:D4)");
    // Arrow keys point as well.
    typed(&mut h, "=");
    key(&mut h, NONE, Key::ArrowUp);
    key(&mut h, NONE, Key::Enter);
    assert_eq!(raw(&mut h, "G3"), "=G2");
}

#[test]
fn mouse_selection_fill_and_resize() {
    let mut h = start(false);
    put(&mut h, &[("A1", "1"), ("A2", "2")]);
    let (a, b) = (at(&mut h, "A1"), at(&mut h, "A2"));
    drag(&mut h, a, b);
    assert_eq!(app(&mut h).range().name(), "A1:A2");
    let p = at(&mut h, "A2") + vec2(44.0, 11.0);
    let q = at(&mut h, "A6");
    drag(&mut h, p, q);
    assert_eq!(text(&mut h, "A6"), "6");
    // Column edge
    let p = at(&mut h, "B1") + vec2(43.0, -22.0);
    drag(&mut h, p, p + vec2(40.0, 0.0));
    assert_eq!(app(&mut h).sheet().col_width(1), 128.0);
    // Header click selects the column.
    let p = at(&mut h, "C1") - vec2(0.0, 22.0);
    click(&mut h, p);
    assert!(app(&mut h).range().full_cols());
    // Wheel
    h.event(Event::PointerMoved(pos2(600.0, 400.0)));
    h.event(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, source: egui::MouseWheelSource::Wheel, delta: vec2(0.0, -400.0), modifiers: NONE, phase: egui::TouchPhase::Move });
    h.run_steps(30);
    assert!(app(&mut h).view().scroll.1 > 300.0);
}

#[test]
fn copy_paste_and_enter_paste() {
    let mut h = start(false);
    table(&mut h);
    go(&mut h, "E2");
    h.event(Event::Copy);
    h.run_steps(2);
    go(&mut h, "E8");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(raw(&mut h, "E8"), "=SUM(B8:D8)");
    go(&mut h, "A10");
    h.event(Event::Paste("5\t6\r\n7\t8\r\n".into()));
    h.run_steps(2);
    assert_eq!(text(&mut h, "B11"), "8");
    assert_eq!(app(&mut h).range().name(), "A10:B11");
    // Enter walks through the block and wraps.
    for want in ["A11", "B10", "B11", "A10"] {
        key(&mut h, NONE, Key::Enter);
        assert_eq!(app(&mut h).cursor().name(), want);
    }
}

#[test]
fn toolbar_and_formula_bar() {
    let mut h = start(false);
    table(&mut h);
    go(&mut h, "A1:E1");
    h.get_by_label(&hexagrid::ui::theme::keys("Bold (Ctrl+B)")).click();
    h.run_steps(3);
    assert!(app(&mut h).sheet().style(pos("E1")).bold);
    h.get_by_label("Centre").click();
    h.run_steps(3);
    go(&mut h, "B2");
    let y = app_bar_y(&mut h);
    click(&mut h, pos2(700.0, y));
    assert!(app(&mut h).edit.as_ref().unwrap().in_bar);
    typed(&mut h, "0");
    shot(&mut h, "bar");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(text(&mut h, "B2"), "12000");
}

/// Middle of the formula bar: just above the column titles.
fn app_bar_y(h: &mut H) -> f32 {
    at(h, "A1").y - 11.0 - 24.0 - 16.0
}

#[test]
fn find_replace_filter_sort() {
    let mut h = start(false);
    table(&mut h);
    key(&mut h, CTRL, Key::H);
    typed(&mut h, "North");
    shot(&mut h, "find");
    h.get_by_label("Replace all").click();
    h.run_steps(3);
    assert_eq!(text(&mut h, "A2"), "");
    key(&mut h, NONE, Key::Escape);
    key(&mut h, CTRL, Key::Z);
    assert_eq!(text(&mut h, "A2"), "North");
    go(&mut h, "B3");
    app(&mut h).sort(true);
    h.run_steps(2);
    assert_eq!(text(&mut h, "A2"), "East");
    assert_eq!(text(&mut h, "E2"), "4530");
    app(&mut h).toggle_filter();
    h.run_steps(2);
    let r = at(&mut h, "A1") + vec2(35.0, 3.0);
    click(&mut h, r);
    shot(&mut h, "filter");
    h.get_by_label("East").click();
    h.run_steps(2);
    h.get_by_label("Apply").click();
    h.run_steps(3);
    assert!(app(&mut h).sheet().filtered_rows.contains(&1));
    assert_eq!(app(&mut h).sheet().filtered_rows.len(), 1);
}

#[test]
fn sheets() {
    let mut h = start(false);
    put(&mut h, &[("A1", "5")]);
    h.get_by_label("Add sheet").click();
    h.run_steps(3);
    assert_eq!(app(&mut h).wb.sheets.len(), 2);
    // Point into another sheet.
    typed(&mut h, "=");
    h.get_by_label("Sheet1").click();
    h.run_steps(30);
    let p = at(&mut h, "A1");
    click(&mut h, p);
    typed(&mut h, "*2");
    key(&mut h, NONE, Key::Enter);
    assert_eq!(raw(&mut h, "A1"), "=Sheet1!A1*2");
    assert_eq!(text(&mut h, "A1"), "10");
    let id = app(&mut h).wb.sheets[0].id;
    app(&mut h).rename_sheet(id, "My data");
    assert_eq!(raw(&mut h, "A1"), "='My data'!A1*2");
}

#[test]
fn bad_formula_keeps_the_entry() {
    let mut h = start(false);
    typed(&mut h, "=1+*");
    key(&mut h, NONE, Key::Enter);
    assert!(!app(&mut h).dialog.is_none());
    shot(&mut h, "error");
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert_eq!(app(&mut h).edit.as_ref().unwrap().text, "=1+*");
    typed(&mut h, "3");
    // The caret is at the problem.
    assert_eq!(app(&mut h).edit.as_ref().unwrap().text, "=1+3*");
    key(&mut h, NONE, Key::Escape);
    assert!(app(&mut h).edit.is_none());
}

#[test]
fn unsaved_changes_are_guarded() {
    let mut h = start(false);
    typed(&mut h, "x");
    key(&mut h, NONE, Key::Enter);
    key(&mut h, CTRL, Key::N);
    assert_eq!(text(&mut h, "A1"), "x");
    shot(&mut h, "unsaved");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert_eq!(text(&mut h, "A1"), "x");
    key(&mut h, CTRL, Key::N);
    h.get_by_label("Don't save").click();
    h.run_steps(3);
    assert_eq!(text(&mut h, "A1"), "");
    assert!(!app(&mut h).dirty());
}

#[test]
fn recovery_after_a_crash() {
    let dir = std::env::temp_dir().join(format!("hexagrid-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rec = dir.join("recovery");
    let mut a = App::new(Some(dir.clone()));
    a.on_sheet(|s| ops::enter_lenient(s, Pos::default(), "keep me"));
    a.now = 100.0;
    a.autosave();
    let file = a.recovery.as_ref().unwrap().file.clone();
    assert!(file.exists());
    // A second window must not take the file of a running one.
    assert!(App::new(Some(dir.clone())).dialog.is_none());
    // A crash leaves the files but frees the lock.
    let copy = rec.join("1-1.hexa");
    std::fs::copy(&file, &copy).unwrap();
    std::fs::write(rec.join("1-1.lock"), b"").unwrap();
    drop(a);
    assert!(!file.exists());
    let mut b = App::new(Some(dir.clone()));
    assert!(matches!(&b.dialog, dialogs::Dialog::Recover(l) if l.len() == 1));
    b.recover(&copy);
    assert_eq!(b.sheet().edit_text(Pos::default()), "keep me");
    assert!(b.dirty() && !copy.exists());
    drop(b);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn showcase(h: &mut H) {
    table(h);
    put(h, &[
        ("A7", "Wrapped text that needs several lines"), ("A9", "Long text runs over empty neighbours to the right"),
        ("B7", "2026-12-23"), ("C7", "12.5%"), ("D7", "$1,234.50"), ("E7", "=1/0"), ("A11", "Merged title"),
    ]);
    let a = app(h);
    a.go_to("A1:E1");
    a.restyle(|_, s| {
        s.bold = true;
        s.fill = Some([27, 100, 190]);
        s.color = Some([255, 255, 255]);
    });
    a.go_to("B2:E5");
    a.restyle(|_, s| s.fmt = "#,##0".into());
    a.borders(hexagrid::ui::app::Borders2::All, [0, 0, 0]);
    a.go_to("A7");
    a.restyle(|_, s| s.wrap = true);
    a.go_to("A11:C12");
    a.merge();
    a.on_sheet(|s| {
        s.cond.push(CondFmt { range: range("B2:D5"), rule: Rule::Greater(1400.0), fill: Some([200, 238, 208]), color: Some([0, 95, 30]), bold: false });
        s.cond.push(CondFmt { range: range("E2:E5"), rule: Rule::DataBar([0x33, 0x8c, 0xed]), fill: None, color: None, bold: false });
        s.notes.insert(pos("B7"), "Delivery date".into());
        s.freeze = (1, 0);
    });
    a.go_to("A1:D5");
    a.add_chart(ChartKind::Column);
    a.go_to("A1:D5");
    a.add_chart(ChartKind::Line);
    a.on_sheet(|s| {
        (s.charts[1].x, s.charts[1].y) = (s.charts[0].x, 330.0);
        s.charts[0].title = "Sales by region".into();
        s.charts[1].title = "Trend".into();
    });
    a.go_to("A1:E5");
    h.run_steps(3);
}

#[test]
fn pictures() {
    for dark in [false, true] {
        let n = if dark { "dark" } else { "light" };
        let mut h = start(dark);
        showcase(&mut h);
        shot(&mut h, &format!("main_{n}"));
        app(&mut h).wb.sheet_mut(1).unwrap().charts.clear();
        for (i, k) in [ChartKind::Bar, ChartKind::StackedColumn, ChartKind::Area, ChartKind::Scatter, ChartKind::Pie, ChartKind::Doughnut].into_iter().enumerate() {
            go(&mut h, if k == ChartKind::Scatter { "B1:D5" } else { "A1:D5" });
            app(&mut h).add_chart(k);
            app(&mut h).on_sheet(|s| {
                let c = s.charts.last_mut().unwrap();
                (c.x, c.y, c.w, c.h) = ((i % 3) as f64 * 410.0 + 5.0, (i / 3) as f64 * 270.0 + 25.0, 400.0, 260.0);
            });
        }
        go(&mut h, "Z1");
        app(&mut h).view().scroll = (0.0, 0.0);
        h.event(Event::PointerMoved(pos2(250.0, 280.0)));
        shot(&mut h, &format!("charts_{n}"));
    }
}

/// Writes a file for a check in another program, and times large sheets.
#[test]
fn large_sheet_stays_fast() {
    let mut h = start(false);
    let id = app(&mut h).active;
    app(&mut h).change(|wb, _| {
        let s = wb.sheet_mut(id).unwrap();
        for r in 0..50_000 {
            for c in 0..5 {
                s.set_content(Pos::new(r, c), Content::Value(Value::Num((r * c) as f64)));
            }
            ops::enter_lenient(s, Pos::new(r, 5), &format!("=SUM(A{0}:E{0})", r + 1));
        }
        Ok(())
    });
    h.run_steps(3);
    let t = std::time::Instant::now();
    for i in 0..20 {
        app(&mut h).view().scroll.1 = i as f64 * 40_000.0;
        h.step();
    }
    let ms = t.elapsed().as_millis() / 20;
    println!("scroll frame: {ms} ms");
    assert!(ms < 60, "{ms} ms per frame");
    let t = std::time::Instant::now();
    go(&mut h, "A1");
    typed(&mut h, "7");
    key(&mut h, NONE, Key::Enter);
    println!("edit: {} ms", t.elapsed().as_millis());
    assert_eq!(text(&mut h, "F1"), "7");
}

#[test]
fn saved_showcase() {
    let mut h = start(false);
    showcase(&mut h);
    let p = std::path::absolute("target/showcase.xlsx").unwrap();
    let a = app(&mut h);
    a.on_sheet(|s| s.validations.push(Validation { range: range("A2:A5"), kind: ValidKind::List(vec!["North".into(), "South".into()]) }));
    a.define_name("SALES", "Sheet1!$B$2:$D$5");
    a.on_sheet(|s| ops::enter_lenient(s, pos("G1"), "=SUM(SALES)"));
    hexagrid::io::save(&p, &a.wb, &a.eng, a.active, b',').unwrap();
    let l = hexagrid::io::load(&p).unwrap();
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    assert_eq!(l.wb.sheets[0].charts.len(), 2);
}

#[test]
fn summary_from_the_dialog() {
    let mut h = start(true);
    app(&mut h).paste_text("City\tYear\tSales\nRome\t2024\t5\nOslo\t2024\t7\nRome\t2025\t6\n");
    h.run_steps(2);
    go(&mut h, "A2");
    dialogs::open_summary(app(&mut h));
    h.run_steps(3);
    h.get_by_label("Create").click();
    h.run_steps(3);
    assert_eq!(app(&mut h).sheet().name, "Summary");
    assert_eq!((text(&mut h, "A3"), text(&mut h, "B3"), text(&mut h, "B4")), ("Rome".into(), "11".into(), "18".into()));
    shot(&mut h, "summary");
    // The same dialog changes it: a second level of rows and a second value.
    dialogs::open_summary(app(&mut h));
    h.run_steps(3);
    for b in ["Add rows", "Add values"] {
        h.get_by_label(b).click();
        h.run_steps(3);
    }
    shot(&mut h, "summary_dialog");
    h.set_size(vec2(390.0, 844.0));
    h.run_steps(4);
    shot(&mut h, "summary_phone");
    h.set_size(vec2(1280.0, 800.0));
    h.run_steps(4);
    h.get_by_label("Change").click();
    h.run_steps(3);
    assert_eq!((text(&mut h, "A3"), text(&mut h, "B1"), text(&mut h, "D1")), ("Oslo total".into(), "Year".into(), "Count of Sales".into()));
    shot(&mut h, "summary_levels");
    key(&mut h, CTRL, Key::Z);
    h.run_steps(2);
    key(&mut h, CTRL, Key::Z);
    h.run_steps(2);
    assert_eq!(app(&mut h).wb.sheets.len(), 1);
}

#[test]
fn every_dialog_opens() {
    let mut h = start(false);
    showcase(&mut h);
    go(&mut h, "B3");
    type Open = fn(&mut App);
    let list: [(&str, Open); 13] = [
        ("split", dialogs::open_split),
        ("functions", dialogs::open_functions),
        ("format", dialogs::open_format),
        ("sort", dialogs::open_sort),
        ("summary", dialogs::open_summary),
        ("goal", dialogs::open_goal),
        ("chart", |a| dialogs::open_chart(a, 1)),
        ("cond", dialogs::open_cond),
        ("valid", dialogs::open_valid),
        ("names", dialogs::open_names),
        ("note", dialogs::open_note),
        ("size", |a| dialogs::open_size(a, ops::Axis::Row)),
        ("help", |a| a.dialog = dialogs::Dialog::Help),
    ];
    for (n, f) in list {
        f(app(&mut h));
        h.run_steps(3);
        assert!(!app(&mut h).dialog.is_none(), "{n} did not open");
        shot(&mut h, &format!("dialog_{n}"));
        key(&mut h, NONE, Key::Escape);
        assert!(app(&mut h).dialog.is_none(), "{n} did not close");
    }
}

/// Loads the workbook named in HEXAGRID_FILE and prints its cells. For checks by hand.
#[test]
#[ignore]
fn dump_file() {
    let p = std::env::var("HEXAGRID_FILE").unwrap();
    let mut h = start(false);
    app(&mut h).open(std::path::Path::new(&p));
    if let dialogs::Dialog::Lossy { items, .. } = std::mem::take(&mut app(&mut h).dialog) {
        println!("not supported: {items:?}");
    }
    let a = app(&mut h);
    for (p, _) in a.sheet().cells.iter() {
        println!("{:5} {:40} {}", p.name(), a.sheet().edit_text(*p), ops::shown(&a.wb, &a.eng, a.sheet(), *p));
    }
    shot(&mut h, "file");
}

/// Every file type saves through the app and opens again; a web page is written for printing.
#[test]
fn save_and_reopen_every_type() {
    for ext in ["hexagrid", "hexa", "xlsx", "csv", "tsv"] {
        let mut h = start(false);
        table(&mut h);
        let p = std::path::absolute(format!("target/again.{ext}")).unwrap();
        assert!(app(&mut h).save_to(&p), "{ext}");
        assert!(!app(&mut h).dirty());
        app(&mut h).load_book(Workbook::default(), None, vec![]);
        app(&mut h).open(&p);
        h.run_steps(3);
        assert_eq!((text(&mut h, "A4"), text(&mut h, "E4")), ("East".into(), "4530".into()), "{ext}");
        assert!(app(&mut h).title().contains(&format!("again.{ext}")));
    }
    let mut h = start(false);
    showcase(&mut h);
    let a = app(&mut h);
    a.on_sheet(|s| {
        s.charts[1].kind = ChartKind::Pie;
        s.col_w.insert(5, 40.0);
        ops::enter_lenient(s, pos("F9"), "123456789");
        ops::enter_lenient(s, pos("F8"), "3.14159265");
    });
    let page = hexagrid::io::to_html(&a.wb, &a.eng, a.active, true);
    assert!(page.matches("<svg").count() == 2 && !page.contains("123456789"));
    assert!(page.contains(">2026-12-23<") && page.contains(">3.14<"));
    std::fs::write("target/print.html", hexagrid::io::to_html(&a.wb, &a.eng, a.active, true)).unwrap();
}

#[derive(Debug)]
struct Dropped(std::path::PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn dropping_a_file_opens_it_after_asking() {
    let p = std::path::absolute("target/dropped.csv").unwrap();
    std::fs::write(&p, "a,b\n1,2\n").unwrap();
    let mut h = start(false);
    typed(&mut h, "mine");
    h.input_mut().dropped_files.push(std::sync::Arc::new(Dropped(p)));
    h.run_steps(4);
    // Unsaved work is protected first.
    assert_eq!(text(&mut h, "A1"), "mine");
    h.get_by_label("Don't save").click();
    h.run_steps(4);
    assert_eq!(text(&mut h, "B2"), "2");
}

/// A picture of this very moment, unlike `shot`.
fn frame(h: &mut H, name: &str) {
    if std::env::var_os("SHOTS").is_some() {
        std::fs::create_dir_all("target/shots").unwrap();
        h.render().unwrap().save(format!("target/shots/{name}.png")).unwrap();
    }
}

#[test]
fn charts_grow_in_and_follow_their_values() {
    let mut h = start_at(false, 1.0 / 60.0);
    table(&mut h);
    app(&mut h).go_to("A1:D5");
    for (i, k) in [ChartKind::Column, ChartKind::Pie, ChartKind::Line].into_iter().enumerate() {
        app(&mut h).go_to("A1:D5");
        app(&mut h).add_chart(k);
        let (x, y) = ([20.0, 480.0, 20.0][i], [130.0, 130.0, 420.0][i]);
        app(&mut h).on_sheet(|s| {
            let c = s.charts.last_mut().unwrap();
            (c.x, c.y, c.w, c.h) = (x, y, 440.0, 270.0);
        });
    }
    app(&mut h).motion.reset();
    h.run_steps(8);
    assert!(app(&mut h).motion.busy);
    frame(&mut h, "motion_charts");
    h.run_steps(60);
    assert!(!app(&mut h).motion.busy, "at rest");
    put(&mut h, &[("B2", "300")]);
    assert!(app(&mut h).motion.busy, "marks move to the new value");
    dialogs::open_format(app(&mut h));
    h.run_steps(5);
    frame(&mut h, "motion_dialog");
    app(&mut h).dialog = dialogs::Dialog::None;
    h.run_steps(60);
    frame(&mut h, "motion_charts_end");
    assert!(!app(&mut h).motion.busy, "at rest again");
}

#[test]
fn animations_move_and_can_be_turned_off() {
    let mut h = start_at(false, 1.0 / 60.0);
    table(&mut h);
    go(&mut h, "A1");
    h.run_steps(20);
    assert!(!app(&mut h).motion.busy, "at rest");
    // The state changes at once; the outline follows.
    app(&mut h).go_to("D4");
    h.step();
    assert_eq!(app(&mut h).cursor(), pos("D4"));
    assert!(app(&mut h).motion.outline[0] < -50.0);
    frame(&mut h, "motion_glide");
    h.run_steps(20);
    assert_eq!(app(&mut h).motion.outline, [0.0; 4]);
    // A long jump scrolls at once, and the picture catches up without overshoot.
    app(&mut h).go_to("A9000");
    h.step();
    let (s, l) = (app(&mut h).view().scroll.1, app(&mut h).motion.scroll.1);
    assert!(s > 100_000.0 && l < 0.0 && l > -800.0, "{s} {l}");
    h.run_steps(20);
    assert_eq!(app(&mut h).motion.scroll, (0.0, 0.0));
    assert!(!app(&mut h).motion.busy, "at rest again");
    app(&mut h).settings.motion = Some(false);
    app(&mut h).go_to("B2");
    h.step();
    let m = &app(&mut h).motion;
    assert!(!m.busy && m.outline == [0.0; 4] && m.scroll == (0.0, 0.0));
}

#[test]
fn goal_seek_finds_the_number() {
    let mut h = start(true);
    let id = app(&mut h).active;
    app(&mut h).on_sheet(|s| {
        for (c, t) in [("A1", "3"), ("A2", "=A1*A1+1"), ("A3", "=PMT(A4/12,360,-200000)"), ("A4", "0.05"), ("A5", "=ROUND(A1,0)"), ("A6", "=SIN(A1)")] {
            ops::enter(s, pos(c), t).unwrap();
        }
    });
    let find = |a: &App, g: &str, w: f64, c: &str| ops::goal_seek(&a.wb, id, pos(g), w, pos(c));
    let a = app(&mut h);
    assert_eq!(find(a, "A2", 145.0, "A1"), Ok(12.0));
    let r = find(a, "A3", 1199.1010503, "A4").unwrap();
    assert!((r - 0.06).abs() < 1e-8, "{r}");
    // Between two steps, out of reach, and the wrong cells.
    for (g, w, c) in [("A5", 2.5, "A1"), ("A6", 2.0, "A1"), ("A1", 1.0, "A4"), ("A2", 1.0, "A3")] {
        assert!(find(a, g, w, c).is_err(), "{g} {w}");
    }
    go(&mut h, "A2");
    dialogs::open_goal(app(&mut h));
    h.run_steps(2);
    for (n, t) in [("Goal", "26"), ("Changing cell", "a1")] {
        h.get_by_label(n).focus();
        h.run_steps(1);
        h.event(eframe::egui::Event::Text(t.into()));
        h.run_steps(2);
    }
    shot(&mut h, "goal");
    h.get_by_label("Find").click();
    h.run_steps(3);
    assert!(app(&mut h).dialog.is_none());
    assert_eq!((text(&mut h, "A1"), text(&mut h, "A2")), ("5".into(), "26".into()));
    key(&mut h, CTRL, Key::Z);
    assert_eq!(text(&mut h, "A1"), "3");
}

#[test]
fn csv_files_keep_their_separator() {
    let mut h = start(true);
    let d = std::env::temp_dir().join(format!("hexagrid-sep-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (a, b) = (d.join("a.csv"), d.join("b.csv"));
    std::fs::write(&a, "Name;Text\nx;1,2\n").unwrap();
    app(&mut h).open(&a);
    assert!(app(&mut h).save_to(&a));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "\u{feff}Name;Text\r\nx;1,2\r\n");
    // Another choice counts for this file and for new ones.
    app(&mut h).set_separator(b'|');
    assert!(app(&mut h).save_to(&a));
    assert!(std::fs::read_to_string(&a).unwrap().contains("Name|Text"));
    app(&mut h).load_book(Workbook::default(), None, vec![]);
    app(&mut h).paste_text("a\tb\n");
    assert!(app(&mut h).save_to(&b));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "\u{feff}a|b\r\n");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn tiny_charts_are_drawn_in_cells() {
    let mut h = start(true);
    let a = app(&mut h);
    let mut wb = a.wb.clone();
    let s = &mut wb.sheets[0];
    for (r, (name, all)) in [("Apples", [3.0, 5.0, 4.0, 8.0, 7.0, 11.0]), ("Pears", [9.0, 7.0, 8.0, 4.0, 5.0, 2.0]), ("Profit", [2.0, -3.0, 4.0, -1.0, 5.0, 6.0])].into_iter().enumerate() {
        let r = r as u32;
        s.set_content(Pos::new(r, 0), Content::Value(Value::text(name)));
        for (c, n) in all.into_iter().enumerate() {
            s.set_content(Pos::new(r, c as u32 + 1), Content::Value(Value::Num(n)));
        }
        for (c, kind) in ["line", "column", "winloss"].into_iter().enumerate() {
            let f = format!("SPARKLINE(B{0}:G{0},\"{kind}\")", r + 1);
            s.set_content(Pos::new(r, c as u32 + 7), Content::Formula(std::sync::Arc::new(hexagrid::io::restore(&f, None))));
        }
        s.row_h.insert(r, 34.0);
    }
    a.change(move |old, _| Ok(*old = wb));
    h.run_steps(3);
    shot(&mut h, "tiny-charts");
    let a = app(&mut h);
    let one = |a: &App, p: &str| hexagrid::spark::of(&a.wb, &a.eng, &a.wb.sheets[0], pos(p));
    assert_eq!(one(a, "I3").unwrap(), (vec![2.0, -3.0, 4.0, -1.0, 5.0, 6.0], hexagrid::spark::Kind::Column));
    assert!(one(a, "A1").is_none() && one(a, "Z9").is_none());
}

#[test]
fn a_column_is_split() {
    let mut h = start(false);
    put(&mut h, &[("A1", "Name"), ("B1", "Age"), ("A2", "Ann  Lee"), ("B2", "30"), ("A3", "Bo van Dyke"), ("B3", "=B2+1"), ("A4", "12"), ("D1", "=SUM(B2:B3)")]);
    go(&mut h, "A2");
    dialogs::open_split(app(&mut h));
    h.run_steps(3);
    shot(&mut h, "split");
    h.get_by_label("Makes 3 columns. What stands to the right moves aside if needed.");
    h.get_by_label("Split").click();
    h.run_steps(3);
    let all = ["A2", "B2", "C2", "A3", "B3", "C3", "A4", "D2", "D3", "F1"].map(|c| text(&mut h, c));
    assert_eq!(all, ["Ann", "Lee", "", "Bo", "van", "Dyke", "12", "30", "31", "61"]);
    key(&mut h, CTRL, Key::Z);
    h.run_steps(2);
    assert_eq!((text(&mut h, "A3"), text(&mut h, "B3")), ("Bo van Dyke".into(), "31".into()));
    let id = app(&mut h).active;
    assert!(app(&mut h).change(|wb, e| ops::split_column(wb, e, id, range("A2:A3"), "#")).is_none());
}

/// Every finished sheet opens without an error in a cell, and is the same after saving.
#[test]
fn finished_sheets() {
    let mut h = start(false);
    for (i, (name, _)) in hexagrid::templates::ALL.iter().enumerate() {
        app(&mut h).guard(hexagrid::ui::app::Next::Template(i));
        h.run_steps(3);
        shot(&mut h, &format!("template_{i}"));
        let a = app(&mut h);
        assert!(!a.dirty(), "{name}");
        for p in a.sheet().cells.keys() {
            assert!(!matches!(a.eng.value(&a.wb, a.active, *p), Value::Err(_)), "{name} {}", p.name());
        }
    }
    app(&mut h).guard(hexagrid::ui::app::Next::Template(0));
    assert_eq!(text(&mut h, "B20"), "380.00");
    app(&mut h).guard(hexagrid::ui::app::Next::Template(1));
    assert_eq!(text(&mut h, "D27"), "264.00");
    app(&mut h).guard(hexagrid::ui::app::Next::Template(2));
    assert_eq!((text(&mut h, "F5"), text(&mut h, "G5")), ("84.6".into(), "B".into()));
}
