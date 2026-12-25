//! Keyboard commands while no text is being edited.

use super::app::{App, Dir, Next};
use super::dialogs::{self, Dialog};
use crate::model::*;
use crate::ops::Axis;
use eframe::egui::{self, Event, Key};

pub fn run(app: &mut App, ctx: &egui::Context) {
    let mac = super::theme::on_mac();
    let mut events = ctx.input(|i| i.events.clone());
    // Option+= also types a character on a Mac.
    if mac && events.iter().any(|e| matches!(e, Event::Key { key: Key::Equals, pressed: true, modifiers: m, .. } if m.alt)) {
        events.retain(|e| !matches!(e, Event::Text(_)));
    }
    for ev in events {
        if app.edit.is_some() {
            // A typed character started an entry; later events go to it.
            if let (Event::Text(t), Some(e)) = (&ev, &mut app.edit) {
                e.text.push_str(t);
                e.caret = e.text.chars().count();
                e.set_caret = Some(e.caret);
            }
            // A scanner can send the text and Enter in one frame.
            if let Event::Key { key: key @ (Key::Enter | Key::Tab), pressed: true, .. } = ev
                && app.commit()
            {
                app.advance(if key == Key::Tab { Dir::Right } else { Dir::Down });
            }
            continue;
        }
        match ev {
            Event::Copy | Event::Cut => {
                if let Some(t) = app.copy(matches!(ev, Event::Cut)) {
                    ctx.copy_text(t);
                }
            }
            Event::Paste(t) => app.paste_text(&t),
            Event::Text(t) if !t.chars().any(char::is_control) => {
                let m = ctx.input(|i| i.modifiers);
                // AltGr characters arrive with Ctrl and Alt pressed.
                // Option types special characters on a Mac.
                if !m.command && (mac || !m.alt) || m.ctrl && m.alt {
                    app.begin_edit(Some(&t), false);
                }
            }
            Event::Key { key, pressed: true, modifiers: m, .. } => key_press(app, ctx, key, m.command, m.shift, m.alt),
            _ => {}
        }
    }
    // The new text field must not see the same keys again.
    if app.edit.is_some() {
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_) | Event::Key { .. } | Event::Paste(_))));
    }
}

fn key_press(app: &mut App, ctx: &egui::Context, key: Key, ctrl: bool, shift: bool, alt: bool) {
    let (r, c) = (app.range(), app.cursor());
    match (key, ctrl, alt) {
        (Key::ArrowUp, _, false) => app.arrow(Dir::Up, ctrl, shift),
        (Key::ArrowDown, _, false) => app.arrow(Dir::Down, ctrl, shift),
        (Key::ArrowLeft, _, false) => app.arrow(Dir::Left, ctrl, shift),
        (Key::ArrowRight, _, false) => app.arrow(Dir::Right, ctrl, shift),
        (Key::ArrowDown, false, true) => dialogs::open_list(app),
        (Key::Enter, false, false) if app.ants => {
            app.paste_clip(crate::ops::PasteMode::All);
            app.ants = false;
        }
        (Key::Enter, false, _) => app.advance(if shift { Dir::Up } else { Dir::Down }),
        (Key::Tab, false, _) => app.advance(if shift { Dir::Left } else { Dir::Right }),
        (Key::Home, _, _) => {
            let f = app.sheet().freeze;
            let p = if ctrl { Pos::new(f.0, f.1) } else { Pos::new(app.sel().head.row, 0) };
            if shift { app.extend_to(p) } else { app.select(p) }
        }
        (Key::End, true, _) => {
            let p = app.sheet().used().unwrap_or_default();
            if shift { app.extend_to(p) } else { app.select(p) }
        }
        (Key::PageUp | Key::PageDown, true, _) => app.next_sheet(if key == Key::PageUp { -1 } else { 1 }),
        (Key::PageUp | Key::PageDown, false, _) => {
            let h = app.sel().head;
            let n = app.page_rows.max(2) - 1;
            let row = if key == Key::PageUp { h.row.saturating_sub(n) } else { (h.row + n).min(MAX_ROWS - 1) };
            let p = Pos::new(row, h.col);
            if shift { app.extend_to(p) } else { app.select(p) }
        }
        (Key::Delete, false, _) if app.chart.is_some() => app.delete_chart(),
        (Key::Delete, false, _) => app.clear(true, false),
        (Key::Backspace, false, _) => app.begin_edit(Some(""), false),
        (Key::F2, false, _) if shift => dialogs::open_note(app),
        (Key::F2, false, _) => app.begin_edit(None, false),
        (Key::F9, false, _) => app.eng.recalc_volatile(&app.wb),
        (Key::F1, false, _) => app.dialog = Dialog::Help,
        (Key::F3, _, _) => dialogs::open_functions(app),
        (Key::F5, false, _) | (Key::G, true, _) => ctx.memory_mut(|m| m.request_focus(egui::Id::unique("name_box"))),
        (Key::Escape, _, _) => {
            app.ants = false;
            app.chart = None;
            app.painter = None;
        }
        (Key::Z, true, _) if shift => app.do_redo(),
        (Key::Z, true, _) => app.do_undo(),
        (Key::Y, true, _) => app.do_redo(),
        (Key::B, true, _) => app.toggle(|s| &mut s.bold),
        (Key::I, true, _) => app.toggle(|s| &mut s.italic),
        (Key::U, true, _) => app.toggle(|s| &mut s.underline),
        (Key::Num5, true, _) => app.toggle(|s| &mut s.strike),
        (Key::Num1, true, _) => dialogs::open_format(app),
        (Key::A, true, _) => {
            let block = crate::ops::region(app.sheet(), c);
            let all = Range::new(Pos::default(), Pos::new(MAX_ROWS - 1, MAX_COLS - 1));
            app.select_range(if block.is_cell() || block == r { all } else { block });
        }
        (Key::Space, true, _) => app.select_range(Range { start: Pos::new(0, r.start.col), end: Pos::new(MAX_ROWS - 1, r.end.col) }),
        (Key::D, true, _) => app.fill_dir(Dir::Down),
        (Key::R, true, _) => app.fill_dir(Dir::Right),
        (Key::Semicolon, true, _) => {
            let n = crate::numfmt::now_serial();
            let t = if shift { crate::numfmt::format(&Value::Num(n), "h:mm") } else { crate::numfmt::format(&Value::Num(n), "yyyy-mm-dd") };
            app.begin_edit(Some(&t.text), false);
        }
        (Key::Equals | Key::Plus, true, _) => match (r.full_rows(), r.full_cols()) {
            (true, false) => app.lines(Axis::Row, true, false),
            (false, true) => app.lines(Axis::Col, true, false),
            _ => app.say("Select whole rows or columns first, then press Ctrl+Plus."),
        },
        (Key::Minus, true, _) => match (r.full_rows(), r.full_cols()) {
            (true, false) => app.lines(Axis::Row, false, false),
            (false, true) => app.lines(Axis::Col, false, false),
            _ => app.say("Select whole rows or columns first, then press Ctrl+Minus."),
        },
        (Key::Equals, false, true) => app.autosum("SUM"),
        (Key::L, true, _) if shift => app.toggle_filter(),
        (Key::F, true, _) => dialogs::open_find(app, false),
        (Key::H, true, _) => dialogs::open_find(app, true),
        (Key::S, true, _) if shift => {
            app.save_as();
        }
        (Key::F12, false, _) if !cfg!(target_arch = "wasm32") => {
            app.save_as();
        }
        (Key::S, true, _) => {
            app.save();
        }
        (Key::O, true, _) => app.guard(Next::Open(None)),
        (Key::N, true, _) => app.guard(Next::New),
        (Key::P, true, _) => app.print(ctx),
        (Key::Num0, true, _) => app.zoom = 1.0,
        _ => {}
    }
}

/// Shift+Space selects rows. It arrives as text, so it is checked first.
pub fn shift_space(app: &mut App, ctx: &egui::Context) {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, Key::Space)) {
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(t) if t == " ")));
        let r = app.range();
        app.select_range(Range { start: Pos::new(r.start.row, 0), end: Pos::new(r.end.row, MAX_COLS - 1) });
    }
}
