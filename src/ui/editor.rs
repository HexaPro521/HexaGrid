//! Text entry in a cell or in the formula bar.

use super::app::{App, Dir, byte_at};
use super::theme::{self, Named};
use crate::formula::{self, Tok};
use crate::functions;
use crate::model::*;
use eframe::egui::{self, Color32, FontId, Id, Key, Modifiers, Rect, TextBuffer, TextFormat, pos2, vec2};

const REF_COLORS: [(u32, u32); 6] = [
    (0x1757ac, 0x6aabf1),
    (0xb8420a, 0xf08a55),
    (0x5a3bd1, 0xa99bf5),
    (0x006c10, 0x53c556),
    (0xb02a66, 0xee7fac),
    (0x00705a, 0x2cc4a6),
];

fn ref_color(i: usize, dark: bool) -> Color32 {
    let (l, d) = REF_COLORS[i % REF_COLORS.len()];
    let n = if dark { d } else { l };
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// References in the edited formula with their highlight colours.
pub fn refs(text: &str, dark: bool) -> Vec<(formula::Ref, usize, usize, Color32)> {
    if !text.starts_with('=') {
        return vec![];
    }
    let mut seen: Vec<String> = vec![];
    formula::lex(text)
        .into_iter()
        .filter_map(|t| {
            let Tok::Ref(r) = t.tok else { return None };
            let k = r.print().replace('$', "");
            let i = seen.iter().position(|s| *s == k).unwrap_or_else(|| {
                seen.push(k);
                seen.len() - 1
            });
            Some((r, t.start, t.end, ref_color(i, dark)))
        })
        .collect()
}

/// The unfinished function name before the caret, and matching functions.
fn completions(text: &str, caret: usize) -> Option<(usize, Vec<&'static functions::FuncInfo>)> {
    if !text.starts_with('=') {
        return None;
    }
    let at = byte_at(text, caret);
    let start = text[..at].rfind(|c: char| !c.is_ascii_alphanumeric() && c != '.')? + 1;
    let word = text[start..at].to_uppercase();
    let inside_text = text[..start].matches('"').count() % 2 == 1;
    let follows = text[at..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '(' || c == '!');
    if word.is_empty() || inside_text || follows || !word.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut list: Vec<_> = functions::all().iter().filter(|f| f.name.starts_with(&word)).collect();
    // An exact match comes first, then the functions people use most.
    const COMMON: [&str; 12] = ["SUM", "AVERAGE", "COUNT", "IF", "MAX", "MIN", "ROUND", "VLOOKUP", "XLOOKUP", "SUMIF", "COUNTIF", "TODAY"];
    list.sort_by_key(|f| (f.name != word, COMMON.iter().position(|c| *c == f.name).unwrap_or(99), f.name));
    list.truncate(9);
    (!list.is_empty()).then_some((start, list))
}

/// The function whose arguments surround the caret, and the argument number.
fn current_call(text: &str, caret: usize) -> Option<(&'static functions::FuncInfo, usize)> {
    let at = byte_at(text, caret);
    let mut stack: Vec<(Option<String>, usize)> = vec![];
    let mut name = None;
    for t in formula::lex(text.get(..at)?) {
        match t.tok {
            Tok::Func(n) => name = Some(n),
            Tok::LParen | Tok::LBrace => stack.push((name.take(), 0)),
            Tok::RParen | Tok::RBrace => {
                stack.pop();
            }
            Tok::Comma | Tok::Semi => {
                if let Some(s) = stack.last_mut() {
                    s.1 += 1;
                }
            }
            _ => {}
        }
    }
    let (n, i) = stack.into_iter().rev().find(|s| s.0.is_some())?;
    Some((functions::info(&n?)?, i))
}

fn accept(app: &mut App) -> bool {
    let Some(e) = &mut app.edit else { return false };
    if e.ac_closed {
        return false;
    }
    let Some((start, list)) = completions(&e.text, e.caret) else { return false };
    let f = list[e.ac.min(list.len() - 1)];
    let at = byte_at(&e.text, e.caret);
    let new = format!("{}(", f.name);
    e.text.replace_range(start..at, &new);
    e.caret = e.text[..start + new.len()].chars().count();
    e.set_caret = Some(e.caret);
    e.ac = 0;
    true
}

/// Keys that end or steer the entry. Runs before the text field sees them.
pub fn keys(app: &mut App, ctx: &egui::Context) {
    let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
    const NONE: Modifiers = Modifiers::NONE;
    // Text that arrived in the same frame before Enter or Tab counts too.
    let early = ctx.input_mut(|i| {
        let end = i.events.iter().position(|e| matches!(e, egui::Event::Key { key: Key::Enter | Key::Tab, pressed: true, .. }))?;
        let mut k = 0;
        let mut out = String::new();
        i.events.retain(|e| {
            k += 1;
            match e {
                egui::Event::Text(t) if k <= end => {
                    out.push_str(t);
                    false
                }
                _ => true,
            }
        });
        Some(out)
    });
    if let (Some(t), Some(e)) = (early.filter(|t| !t.is_empty()), &mut app.edit) {
        let at = byte_at(&e.text, e.caret);
        e.text.insert_str(at, &t);
        e.caret += t.chars().count();
        e.set_caret = Some(e.caret);
    }
    const SHIFT: Modifiers = Modifiers::SHIFT;
    if hit(Modifiers::ALT, Key::Enter) {
        if let Some(e) = &mut app.edit {
            let at = byte_at(&e.text, e.caret);
            e.text.insert(at, '\n');
            e.caret += 1;
            e.set_caret = Some(e.caret);
        }
        return;
    }
    if hit(Modifiers::COMMAND, Key::Enter) {
        app.commit_to(true);
        return;
    }
    for (m, k, d) in [
        (SHIFT, Key::Enter, Dir::Up),
        (NONE, Key::Enter, Dir::Down),
        (SHIFT, Key::Tab, Dir::Left),
        (NONE, Key::Tab, Dir::Right),
    ] {
        if hit(m, k) {
            if k == Key::Tab && m == NONE && accept(app) {
                return;
            }
            if app.commit() {
                app.advance(d);
            }
            return;
        }
    }
    if hit(NONE, Key::Escape) {
        app.cancel_edit();
        return;
    }
    if hit(NONE, Key::F4) {
        app.cycle_abs();
    }
    if hit(NONE, Key::F2)
        && let Some(e) = &mut app.edit
    {
        e.quick = !e.quick;
    }
    if hit(Modifiers::COMMAND, Key::S) {
        app.save();
        return;
    }
    let open = app.edit.as_ref().filter(|e| !e.ac_closed).and_then(|e| completions(&e.text, e.caret)).map(|c| c.1.len());
    if let (Some(n), Some(e)) = (open, &mut app.edit) {
        if hit(NONE, Key::ArrowDown) {
            e.ac = (e.ac + 1) % n;
        }
        if hit(NONE, Key::ArrowUp) {
            e.ac = (e.ac + n - 1) % n;
        }
        return;
    }
    if !app.edit.as_ref().is_some_and(|e| e.quick && !e.in_bar) {
        return;
    }
    for (k, d) in [(Key::ArrowUp, Dir::Up), (Key::ArrowDown, Dir::Down), (Key::ArrowLeft, Dir::Left), (Key::ArrowRight, Dir::Right)] {
        for m in [SHIFT, NONE] {
            if hit(m, k) {
                if app.can_point() {
                    app.point_arrow(d, m == SHIFT);
                } else if app.commit() {
                    app.advance(d);
                }
                return;
            }
        }
    }
}

/// Shows the text field in `rect` and returns the area it used.
pub fn field(app: &mut App, ui: &mut egui::Ui, rect: Rect, bar: bool, font: FontId, wrap: bool) -> Rect {
    let id = Id::unique(("editor", bar));
    let th = theme::get(ui.ctx());
    let Some(mut e) = app.edit.take() else { return rect };
    let target = e.in_bar == bar;
    if target && e.focus {
        ui.memory_mut(|m| m.request_focus(id));
        e.focus = false;
    }
    if target && let Some(c) = e.set_caret.take() {
        let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(c))));
        st.store(ui.ctx(), id);
    }
    let mut layouter = |ui: &egui::Ui, buf: &dyn TextBuffer, width: f32| {
        let t = buf.as_str();
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = if wrap { width } else { f32::INFINITY };
        let fmt = |c| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
        let mut last = 0;
        // Lexed again here, because this runs after the key press.
        for (_, a, b, c) in refs(t, th.dark) {
            job.append(&t[last..a], 0.0, fmt(th.text));
            job.append(&t[a..b], 0.0, fmt(c));
            last = b;
        }
        job.append(&t[last..], 0.0, fmt(th.text));
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let before = e.text.clone();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Min)));
    let out = egui::TextEdit::multiline(&mut e.text)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .desired_rows(1)
        .desired_width(rect.width())
        .lock_focus(true)
        .layouter(&mut layouter)
        .show(&mut child);
    if e.text != before {
        e.point = None;
        e.point_sel = None;
        e.ac = 0;
        e.ac_closed = false;
    }
    if out.response.has_focus() {
        if !target {
            e.in_bar = bar;
            e.quick = false;
        }
        if e.set_caret.is_none()
            && let Some(c) = out.cursor_range
        {
            e.caret = c.primary.index.0;
        }
    }
    let used = out.response.response.clone().named(if bar { "Formula bar" } else { "Cell entry" }).rect;
    app.edit = Some(e);
    used
}

/// Function list or argument help below the active field.
pub fn help(app: &mut App, ctx: &egui::Context, below: Rect) {
    let th = theme::get(ctx);
    let Some(e) = &app.edit else { return };
    let list = if e.ac_closed { None } else { completions(&e.text, e.caret) };
    let call = current_call(&e.text, e.caret);
    if list.is_none() && call.is_none() {
        return;
    }
    let ac = e.ac;
    let mut chosen = None;
    egui::Area::new(Id::unique("formula_help"))
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(below.min.x, below.max.y + 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                ui.set_max_width(460.0);
                if let Some((_, list)) = &list {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (i, f) in list.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(vec2(430.0, 24.0), egui::Sense::click());
                        if i == ac || resp.hovered() {
                            ui.painter().rect_filled(r, 4, if i == ac { th.header_on } else { th.grid });
                        }
                        let y = r.center().y;
                        let bold = FontId::new(13.0, theme::family(true, false));
                        let end = ui.painter().text(pos2(r.min.x + 8.0, y), egui::Align2::LEFT_CENTER, f.name, bold, th.text).max.x;
                        ui.painter().text(pos2(end.max(r.min.x + 130.0) + 10.0, y), egui::Align2::LEFT_CENTER, f.desc, FontId::proportional(12.0), th.muted);
                        if resp.clicked() {
                            chosen = Some(i);
                        }
                    }
                } else if let Some((f, i)) = call {
                    let mut job = egui::text::LayoutJob::default();
                    let fmt = |b, c| TextFormat { font_id: FontId::new(13.0, theme::family(b, false)), color: c, ..Default::default() };
                    job.append(f.name, 0.0, fmt(true, th.text));
                    job.append("(", 0.0, fmt(false, th.text));
                    let args: Vec<&str> = f.args.split(", ").collect();
                    let cur = i.min(args.len() - 1);
                    for (k, a) in args.iter().enumerate() {
                        if k > 0 {
                            job.append(", ", 0.0, fmt(false, th.muted));
                        }
                        job.append(a, 0.0, fmt(k == cur, if k == cur { th.accent } else { th.muted }));
                    }
                    job.append(")", 0.0, fmt(false, th.text));
                    ui.label(job);
                    ui.label(egui::RichText::new(f.desc).size(12.0).color(th.muted));
                }
            });
        });
    if let Some(i) = chosen {
        if let Some(e) = &mut app.edit {
            e.ac = i;
            e.focus = true;
        }
        accept(app);
    }
}

/// Ranges of the edited formula that lie on the visible sheet.
pub fn marks(app: &App, dark: bool) -> Vec<(Range, Color32)> {
    let Some(e) = &app.edit else { return vec![] };
    let own = app.wb.sheet(e.sheet).map(|s| s.name.to_lowercase()).unwrap_or_default();
    let here = app.sheet().name.to_lowercase();
    refs(&e.text, dark)
        .into_iter()
        .filter(|(r, ..)| r.sheet.as_ref().map_or(own.clone(), |s| s.to_lowercase()) == here)
        .map(|(r, _, _, c)| (r.range(), c))
        .collect()
}
