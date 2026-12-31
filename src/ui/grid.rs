//! The sheet view: layout, drawing and mouse input.

use super::app::{App, Sel};
use super::theme::{self, Theme};
use super::{charts, dialogs, editor, panels};
use crate::cond::{self, Look};
use crate::model::*;
use crate::numfmt;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use std::sync::Arc;

/// Positions along rows or columns, with only the exceptions stored.
#[derive(Default, Debug)]
pub struct Axis2 {
    default: f64,
    max: u32,
    /// (index, start position, size)
    items: Vec<(u32, f64, f64)>,
}

impl Axis2 {
    pub fn new(default: f32, max: u32, sizes: impl Iterator<Item = (u32, f32)>) -> Axis2 {
        let d = default as f64;
        let mut items: Vec<(u32, f64, f64)> = sizes.map(|(i, s)| (i, 0.0, s as f64)).collect();
        items.sort_by_key(|x| x.0);
        items.dedup_by_key(|x| x.0);
        let mut delta = 0.0;
        for x in &mut items {
            x.1 = x.0 as f64 * d + delta;
            delta += x.2 - d;
        }
        Axis2 { default: d, max, items }
    }
    pub fn pos(&self, i: u32) -> f64 {
        match self.items.partition_point(|x| x.0 < i).checked_sub(1) {
            None => i as f64 * self.default,
            Some(k) => {
                let (j, p, s) = self.items[k];
                p + s + (i - j - 1) as f64 * self.default
            }
        }
    }
    pub fn size(&self, i: u32) -> f64 {
        self.items.binary_search_by_key(&i, |x| x.0).map_or(self.default, |k| self.items[k].2)
    }
    /// The visible line that covers a position.
    pub fn at(&self, p: f64) -> u32 {
        let p = p.max(0.0);
        let i = match self.items.partition_point(|x| x.1 <= p).checked_sub(1) {
            None => (p / self.default) as u32,
            Some(k) => {
                let (j, s, w) = self.items[k];
                if p < s + w { j } else { j + 1 + ((p - s - w) / self.default) as u32 }
            }
        };
        i.min(self.max - 1)
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
pub enum Drag {
    #[default]
    None,
    Select,
    Rows(u32),
    Cols(u32),
    /// Line, size at the start, pointer at the start, size now.
    SizeCol(u32, f32, f32, f32),
    SizeRow(u32, f32, f32, f32),
    Fill(Range, Range),
    Point(Pos),
    /// Chart, pointer offset, position now.
    ChartMove(u64, Vec2, (f64, f64)),
    ChartSize(u64, f32, f32),
    ScrollV(f32),
    ScrollH(f32),
    /// A finger on a cell: where it was put down, the scroll position then, and whether it moved.
    Finger(Pos2, (f64, f64), Pos, bool),
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Corner,
    Col(u32),
    Row(u32),
    ColEdge(u32),
    RowEdge(u32),
    Handle,
    FilterButton(u32),
    ListButton,
    Chart(u64),
    ChartCorner(u64),
    BarV,
    BarH,
    Cell(Pos),
    None,
}

const BAR: f32 = 13.0;

/// Screen geometry of one frame.
struct Geo {
    full: Rect,
    body: Rect,
    split: Pos2,
    z: f64,
    scroll: (f64, f64),
    freeze: (u32, u32),
    rows: Arc<Axis2>,
    cols: Arc<Axis2>,
}

impl Geo {
    fn x(&self, c: u32) -> f32 {
        let s = if c < self.freeze.1 { 0.0 } else { self.scroll.0 };
        self.body.min.x + ((self.cols.pos(c) - s) * self.z) as f32
    }
    fn y(&self, r: u32) -> f32 {
        let s = if r < self.freeze.0 { 0.0 } else { self.scroll.1 };
        self.body.min.y + ((self.rows.pos(r) - s) * self.z) as f32
    }
    fn col_at(&self, x: f32) -> u32 {
        let s = if x < self.split.x { 0.0 } else { self.scroll.0 };
        self.cols.at((x - self.body.min.x) as f64 / self.z + s)
    }
    fn row_at(&self, y: f32) -> u32 {
        let s = if y < self.split.y { 0.0 } else { self.scroll.1 };
        self.rows.at((y - self.body.min.y) as f64 / self.z + s)
    }
    fn rect(&self, r: Range) -> Rect {
        let e = (r.end.row, r.end.col);
        Rect::from_min_max(
            pos2(self.x(r.start.col), self.y(r.start.row)),
            pos2(self.x(e.1) + (self.cols.size(e.1) * self.z) as f32, self.y(e.0) + (self.rows.size(e.0) * self.z) as f32),
        )
    }
    /// Visible lines as (index, start, size) in screen units.
    fn list(&self, cols: bool, frozen: bool) -> Vec<(u32, f32, f32)> {
        let (ax, n, start, split, end) = if cols {
            (&self.cols, self.freeze.1, self.body.min.x, self.split.x, self.body.max.x)
        } else {
            (&self.rows, self.freeze.0, self.body.min.y, self.split.y, self.body.max.y)
        };
        let scroll = if cols { self.scroll.0 } else { self.scroll.1 };
        let mut out = vec![];
        let (mut p, off) = if frozen { (0.0, 0.0) } else { (ax.pos(n) + scroll, scroll) };
        if frozen && n == 0 {
            return out;
        }
        loop {
            let i = ax.at(p);
            let (a, w) = (ax.pos(i), ax.size(i));
            let s = start + ((a - off) * self.z) as f32;
            if s >= end || frozen && (i >= n || s >= split) || w == 0.0 {
                return out;
            }
            out.push((i, s, (w * self.z) as f32));
            if i + 1 >= ax.max {
                return out;
            }
            p = a + w;
        }
    }
    fn chart_rect(&self, c: &Chart) -> Rect {
        let o = pos2(
            self.body.min.x + ((c.x - self.scroll.0) * self.z) as f32,
            self.body.min.y + ((c.y - self.scroll.1) * self.z) as f32,
        );
        Rect::from_min_size(o, vec2(c.w, c.h) * self.z as f32)
    }
}

pub fn refresh(app: &mut App) {
    let key = (app.active, app.rev, app.eng.generation);
    if app.cache.key == Some(key) {
        return;
    }
    let s = app.sheet();
    let rows = s.row_h.keys().chain(s.hidden_rows.iter()).chain(s.filtered_rows.iter()).map(|r| (*r, s.row_height(*r)));
    let cols = s.col_w.keys().chain(s.hidden_cols.iter()).map(|c| (*c, s.col_width(*c)));
    let rows = Arc::new(Axis2::new(DEFAULT_ROW_H, MAX_ROWS, rows));
    let cols = Arc::new(Axis2::new(DEFAULT_COL_W, MAX_COLS, cols));
    let cond = cond::prepare(&app.wb, &app.eng, s);
    let used = s.used();
    app.cache = super::app::Cache { key: Some(key), rows, cols, cond, used };
}

fn text_job(t: &str, st: &Style, bold: bool, z: f32, color: Color32, wrap: f32) -> egui::text::LayoutJob {
    let font = FontId::new(st.size as f32 / 10.0 * 4.0 / 3.0 * z, theme::cell_family(st.bold || bold, st.italic));
    let line = |on| if on { Stroke::new((1.0 * z).max(1.0), color) } else { Stroke::NONE };
    let fmt = egui::TextFormat { font_id: font, color, underline: line(st.underline), strikethrough: line(st.strike), ..Default::default() };
    let mut j = egui::text::LayoutJob::single_section(t.to_string(), fmt);
    j.wrap.max_width = wrap;
    j.break_on_newline = wrap.is_finite();
    j
}

/// Grows rows so that wrapped or large text fits.
fn fit_rows(app: &mut App, ctx: &egui::Context) {
    for (id, a, b) in std::mem::take(&mut app.fit_rows) {
        let Some(s) = app.wb.sheet(id) else { continue };
        let Some(u) = s.used() else { continue };
        let mut out = vec![];
        for r in a..=b.min(u.row).min(a + 2000) {
            let mut need = DEFAULT_ROW_H;
            for (p, _) in s.cells_in(Range::new(Pos::new(r, 0), Pos::new(r, u.col))) {
                let st = s.style(*p);
                if st.size <= 120 && !st.wrap || s.merge_at(*p).is_some() {
                    continue;
                }
                let t = crate::ops::shown(&app.wb, &app.eng, s, *p);
                let w = if st.wrap { s.col_width(p.col) - 8.0 } else { f32::INFINITY };
                let g = ctx.fonts_mut(|f| f.layout_job(text_job(&t, st, false, 1.0, Color32::BLACK, w)));
                need = need.max(g.size().y.ceil() + 4.0);
            }
            if (s.row_h.contains_key(&r) || need > DEFAULT_ROW_H) && !s.hidden_rows.contains(&r) {
                out.push((r, need.min(600.0)));
            }
        }
        if let Some(s) = app.wb.sheet_mut(id) {
            for (r, h) in out {
                s.row_h.insert(r, h);
            }
        }
        app.cache.key = None;
    }
}

pub fn fit_cols(app: &mut App, ctx: &egui::Context, cols: Range) {
    let s = app.sheet();
    let mut out = vec![];
    for c in cols.start.col..=cols.end.col.min(app.cache.used.map_or(0, |u| u.col)) {
        let mut w: f32 = 0.0;
        let col = Range::new(Pos::new(0, c), Pos::new(MAX_ROWS - 1, c));
        for (p, _) in s.cells_in(col).take(5000) {
            let st = s.style(*p);
            if st.wrap || s.merge_at(*p).is_some() {
                continue;
            }
            let t = crate::ops::shown(&app.wb, &app.eng, s, *p);
            let g = ctx.fonts_mut(|f| f.layout_job(text_job(&t, st, false, 1.0, Color32::BLACK, f32::INFINITY)));
            let extra = if s.filter.as_ref().is_some_and(|f| f.range.start.row == p.row) { 20.0 } else { 0.0 };
            w = w.max(g.size().x + 12.0 + extra);
        }
        if w > 0.0 {
            out.push((c, w.clamp(24.0, 700.0).ceil()));
        }
    }
    app.on_sheet(|s| {
        for (c, w) in out {
            s.col_w.insert(c, w);
        }
    });
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let th = theme::get(&ctx);
    fit_rows(app, &ctx);
    refresh(app);
    let full = ui.available_rect_before_wrap();
    let grid_id = Id::unique("grid");
    let resp = ui.interact(full, grid_id, Sense::click_and_drag());
    let z = app.zoom;
    if resp.hovered() {
        let zoom = ctx.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            app.zoom = (z * zoom).clamp(0.4, 4.0);
        }
        let d = ctx.input(|i| i.smooth_scroll_delta());
        let d = d + ctx.input(|i| i.multi_touch()).map_or(vec2(0.0, 0.0), |t| {
            // Two fingers move and zoom, whatever the first one began.
            app.drag = Drag::None;
            t.translation_delta
        });
        let v = app.view();
        v.scroll.0 = (v.scroll.0 - (d.x / z) as f64).max(0.0);
        v.scroll.1 = (v.scroll.1 - (d.y / z) as f64).max(0.0);
    }

    // Geometry. The row header is as wide as its longest number.
    let head_h = (24.0 * z).max(16.0);
    let freeze = app.sheet().freeze;
    let scroll = app.view().scroll;
    let rows = app.cache.rows.clone();
    let cols = app.cache.cols.clone();
    let last = rows.at(rows.pos(freeze.0) + scroll.1 + (full.height() / z) as f64) + 1;
    let head_w = (18.0 + last.to_string().len().max(2) as f32 * 8.0) * z;
    let body = Rect::from_min_max(full.min + vec2(head_w, head_h), full.max - vec2(BAR, BAR));
    if body.width() < 30.0 || body.height() < 30.0 {
        return;
    }
    let split = pos2(
        (body.min.x + (cols.pos(freeze.1) * z as f64) as f32).min(body.max.x),
        (body.min.y + (rows.pos(freeze.0) * z as f64) as f32).min(body.max.y),
    );
    let mut g = Geo { full, body, split, z: z as f64, scroll, freeze, rows, cols };
    app.page_rows = ((body.max.y - split.y) / (DEFAULT_ROW_H * z)) as u32;
    if app.reveal {
        app.reveal = false;
        let p = app.edit.as_ref().filter(|e| e.sheet == app.active && e.point.is_none()).map_or(app.sel().head, |e| e.pos);
        let v = app.view();
        let before = v.scroll;
        let fit = |ax: &Axis2, i: u32, n: u32, view: f64, s: &mut f64| {
            if i < n {
                return;
            }
            let base = ax.pos(n);
            let (a, b) = (ax.pos(i) - base, ax.pos(i) - base + ax.size(i));
            if b > *s + view {
                *s = b - view;
            }
            *s = s.min(a).max(0.0);
        };
        fit(&g.cols, p.col, freeze.1, ((body.max.x - split.x) / z) as f64, &mut v.scroll.0);
        fit(&g.rows, p.row, freeze.0, ((body.max.y - split.y) / z) as f64, &mut v.scroll.1);
        let after = v.scroll;
        let view = (((body.max.x - split.x) / z) as f64, ((body.max.y - split.y) / z) as f64);
        if after != before {
            app.motion.scrolled(before, after, view);
        }
    }
    if matches!(app.drag, Drag::ScrollV(_) | Drag::ScrollH(_)) {
        app.motion.scroll = (0.0, 0.0);
    }
    // Input goes to what is on the screen, also while it moves.
    g.scroll = lagging(app);

    let hit = ctx.input(|i| i.pointer.latest_pos()).filter(|_| resp.contains_pointer()).map_or(Hit::None, |p| hit_test(app, &g, p));
    mouse(app, &ctx, &g, &resp, &hit);
    refresh(app);
    g.rows = app.cache.rows.clone();
    g.cols = app.cache.cols.clone();
    g.scroll = lagging(app);
    let sel = app.ranges()[0];
    app.motion.select(app.active, sel, |r| {
        let (a, b) = (r.start, r.end);
        [g.cols.pos(a.col), g.rows.pos(a.row), g.cols.pos(b.col) + g.cols.size(b.col), g.rows.pos(b.row) + g.rows.size(b.row)]
    });
    if app.ants && app.motion.on {
        ctx.request_repaint_after_secs(0.05);
    }

    paint(app, ui, &g, &th);
    app.cursor_rect = g.rect(Range::cell(app.cursor()));
    let pointer = ctx.input(|i| i.pointer.hover_pos()).filter(|_| resp.hovered());
    paint_charts(app, ui, &g, &th, pointer, &hit);
    paint_headers(app, ui, &g, &th);
    paint_bars(app, ui, &g, &th);

    // The editor sits on top of the cell.
    if let Some(e) = app.edit.clone()
        && e.sheet == app.active
    {
        let st = app.sheet().style(e.pos).clone();
        let cell = app.sheet().merge_at(e.pos).unwrap_or(Range::cell(e.pos));
        let r = g.rect(cell);
        let font = FontId::new(st.size as f32 / 10.0 * 4.0 / 3.0 * z, theme::cell_family(st.bold, st.italic));
        let line = ui.fonts_mut(|f| f.layout_no_wrap(e.text.clone(), font.clone(), th.text)).size();
        let room = (body.max.x - r.min.x - 6.0).max(60.0);
        let wrap = st.wrap || line.x + 14.0 > room;
        let w = if wrap { r.width().max(room.min(line.x + 14.0)) } else { r.width().max(line.x + 14.0) };
        let lines = (line.x / (w - 8.0)).ceil().max(1.0);
        let h = r.height().max(if wrap { lines * line.y } else { line.y } + 4.0);
        let area = Rect::from_min_size(r.min, vec2(w, h)).intersect(Rect::from_min_max(body.min, pos2(f32::MAX, f32::MAX)));
        let shown = area.min.x < body.max.x && area.min.y < body.max.y && r.max.y > body.min.y && r.max.x > body.min.x;
        if shown {
            let p = ui.painter_at(full);
            p.rect(area, 0, th.sheet, Stroke::new(2.0, th.accent), StrokeKind::Outside);
            let pad = ((h - if wrap { lines * line.y } else { line.y }) / 2.0).max(1.0);
            let inner = Rect::from_min_max(area.min + vec2(4.0, pad), area.max - vec2(2.0, 0.0));
            let used = editor::field(app, ui, inner, false, font, wrap);
            if app.edit.as_ref().is_some_and(|e| !e.in_bar) {
                editor::help(app, &ctx, area.union(used));
            }
        }
    }

    // Keyboard focus stays with the grid unless something else needs it.
    if app.edit.is_none() && app.dialog.is_none() && app.rename.is_none() && ctx.memory(|m| m.focused().is_none_or(|f| f == Id::unique(("editor", false)) || f == Id::unique(("editor", true)))) {
        ctx.memory_mut(|m| m.request_focus(grid_id));
    }
    ctx.memory_mut(|m| {
        m.set_focus_lock_filter(grid_id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
    });

    if let Hit::Cell(p) = hit
        && app.drag == Drag::None
        && app.edit.is_none()
        && !egui::Popup::is_any_open(&ctx)
    {
        let mut tip = vec![];
        if let Some(n) = app.sheet().notes.get(&p) {
            tip.push(n.to_string());
        }
        if let Value::Err(e) = app.eng.value(&app.wb, app.active, p) {
            tip.push(e.explain().to_string());
        }
        if !tip.is_empty() {
            resp.clone().on_hover_text_at_pointer(tip.join("\n"));
        }
    }
    resp.context_menu(|ui| panels::cell_menu(app, ui));
}

fn lagging(app: &mut App) -> (f64, f64) {
    let (s, l) = (app.view().scroll, app.motion.scroll);
    ((s.0 + l.0).max(0.0), (s.1 + l.1).max(0.0))
}

fn hit_test(app: &App, g: &Geo, p: Pos2) -> Hit {
    let near = 4.0;
    if !g.full.contains(p) {
        return Hit::None;
    }
    if p.x > g.body.max.x {
        return if p.y < g.body.max.y { Hit::BarV } else { Hit::None };
    }
    if p.y > g.body.max.y {
        return Hit::BarH;
    }
    let (in_x, in_y) = (p.x >= g.body.min.x, p.y >= g.body.min.y);
    match (in_x, in_y) {
        (false, false) => return Hit::Corner,
        (true, false) => {
            let c = g.col_at(p.x);
            let (a, b) = (g.x(c), g.x(c) + (g.cols.size(c) * g.z) as f32);
            if b - p.x < near {
                return Hit::ColEdge(c);
            }
            // The left edge belongs to the column before, even if it is hidden.
            return if p.x - a < near && c > 0 { Hit::ColEdge(c - 1) } else { Hit::Col(c) };
        }
        (false, true) => {
            let r = g.row_at(p.y);
            let (a, b) = (g.y(r), g.y(r) + (g.rows.size(r) * g.z) as f32);
            if b - p.y < near {
                return Hit::RowEdge(r);
            }
            return if p.y - a < near && r > 0 { Hit::RowEdge(r - 1) } else { Hit::Row(r) };
        }
        _ => {}
    }
    let s = app.sheet();
    for c in s.charts.iter().rev() {
        let r = g.chart_rect(c);
        if app.chart == Some(c.id) && Rect::from_center_size(r.max, vec2(16.0, 16.0)).contains(p) {
            return Hit::ChartCorner(c.id);
        }
        if r.contains(p) {
            return Hit::Chart(c.id);
        }
    }
    if app.edit.is_none() {
        let r = g.rect(app.range());
        if app.ranges().len() == 1 && Rect::from_center_size(r.max, vec2(11.0, 11.0)).contains(p) {
            return Hit::Handle;
        }
        if has_list(app) && list_button(g, app.cursor()).contains(p) {
            return Hit::ListButton;
        }
    }
    let c = Pos::new(g.row_at(p.y), g.col_at(p.x));
    if let Some(f) = &s.filter
        && f.range.start.row == c.row
        && f.range.contains(c)
        && filter_button(g, c).contains(p)
    {
        return Hit::FilterButton(c.col);
    }
    Hit::Cell(c)
}

fn has_list(app: &App) -> bool {
    let c = app.cursor();
    app.sheet().validations.iter().any(|v| v.range.contains(c) && matches!(v.kind, ValidKind::List(_) | ValidKind::ListRange(_)))
}

fn list_button(g: &Geo, p: Pos) -> Rect {
    let r = g.rect(Range::cell(p));
    Rect::from_min_size(pos2(r.max.x + 2.0, r.min.y), vec2(18.0, r.height().min(24.0 * g.z as f32)))
}

fn filter_button(g: &Geo, p: Pos) -> Rect {
    let r = g.rect(Range::cell(p));
    let w = (17.0 * g.z as f32).min(r.width());
    Rect::from_min_max(pos2(r.max.x - w - 1.0, r.max.y - w - 1.0), r.max - vec2(1.0, 1.0))
}

/// Total scrollable size and the visible part, in unzoomed pixels.
fn extent(app: &App, g: &Geo, vertical: bool) -> (f64, f64) {
    let used = app.cache.used.unwrap_or_default();
    let (ax, n, view, scroll, last, spare) = if vertical {
        (&g.rows, g.freeze.0, g.body.max.y - g.split.y, g.scroll.1, used.row, 40)
    } else {
        (&g.cols, g.freeze.1, g.body.max.x - g.split.x, g.scroll.0, used.col, 8)
    };
    let view = view as f64 / g.z;
    let end = ax.pos((last + spare).min(ax.max)) - ax.pos(n);
    (end.max(scroll + view), view)
}

fn thumb(app: &App, g: &Geo, vertical: bool) -> (Rect, Rect) {
    let (total, view) = extent(app, g, vertical);
    let scroll = if vertical { g.scroll.1 } else { g.scroll.0 };
    let track = if vertical {
        Rect::from_min_max(pos2(g.body.max.x, g.full.min.y), pos2(g.full.max.x, g.body.max.y))
    } else {
        Rect::from_min_max(pos2(g.full.min.x, g.body.max.y), pos2(g.body.max.x, g.full.max.y))
    };
    let len = if vertical { track.height() } else { track.width() };
    let size = ((view / total) as f32 * len).clamp(28.0f32.min(len), len);
    let t = if total > view { (scroll / (total - view)) as f32 } else { 0.0 };
    let at = t.clamp(0.0, 1.0) * (len - size);
    let r = if vertical {
        Rect::from_min_size(track.min + vec2(0.0, at), vec2(track.width(), size))
    } else {
        Rect::from_min_size(track.min + vec2(at, 0.0), vec2(size, track.height()))
    };
    (track, r)
}

fn mouse(app: &mut App, ctx: &egui::Context, g: &Geo, resp: &egui::Response, hit: &Hit) {
    let (pressed, down, right, m, pos) = ctx.input(|i| {
        (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.secondary_pressed(), i.modifiers, i.pointer.latest_pos())
    });
    let Some(p) = pos else { return };
    let shown = if app.drag == Drag::None { hit.clone() } else { Hit::None };
    match (&app.drag, &shown) {
        (Drag::SizeCol(..), _) | (_, Hit::ColEdge(_)) => ctx.set_cursor_icon(CursorIcon::ResizeColumn),
        (Drag::SizeRow(..), _) | (_, Hit::RowEdge(_)) => ctx.set_cursor_icon(CursorIcon::ResizeRow),
        (Drag::Fill(..), _) | (_, Hit::Handle) => ctx.set_cursor_icon(CursorIcon::Crosshair),
        (Drag::ChartSize(..), _) | (_, Hit::ChartCorner(_)) => ctx.set_cursor_icon(CursorIcon::ResizeNwSe),
        (Drag::ChartMove(..), _) => ctx.set_cursor_icon(CursorIcon::Grabbing),
        (_, Hit::FilterButton(_) | Hit::ListButton) => ctx.set_cursor_icon(CursorIcon::PointingHand),
        (_, Hit::Cell(_)) => ctx.set_cursor_icon(CursorIcon::Cell),
        _ => {}
    }
    if resp.double_clicked() {
        match hit {
            Hit::Cell(_) if app.edit.is_none() => app.begin_edit(None, false),
            Hit::ColEdge(c) => {
                let sel = app.range();
                let one = Range::cell(Pos::new(0, *c));
                fit_cols(app, ctx, if sel.full_cols() && sel.contains(Pos::new(0, *c)) { sel } else { one });
            }
            Hit::RowEdge(r) => {
                app.on_sheet(|s| s.row_h.remove(r));
                app.fit_rows.push((app.active, *r, *r));
            }
            Hit::Handle => fill_down(app),
            Hit::Chart(id) => dialogs::open_chart(app, *id),
            _ => {}
        }
        app.drag = Drag::None;
        return;
    }
    if right && resp.contains_pointer() && app.edit.is_none() {
        match hit {
            Hit::Cell(c) if !app.ranges().iter().any(|r| r.contains(*c)) => app.select(*c),
            Hit::Cell(_) => app.chart = None,
            Hit::Row(r) if !app.ranges().iter().any(|x| x.full_rows() && x.contains(Pos::new(*r, 0))) => {
                app.select_range(Range::new(Pos::new(*r, 0), Pos::new(*r, MAX_COLS - 1)))
            }
            Hit::Col(c) if !app.ranges().iter().any(|x| x.full_cols() && x.contains(Pos::new(0, *c))) => {
                app.select_range(Range::new(Pos::new(0, *c), Pos::new(MAX_ROWS - 1, *c)))
            }
            Hit::Chart(id) => app.chart = Some(*id),
            _ => {}
        }
        return;
    }
    if pressed && resp.contains_pointer() {
        ctx.memory_mut(|m| m.request_focus(resp.id));
        // A finger scrolls. On what is already selected it extends the selection instead.
        if let Hit::Cell(c) = hit
            && ctx.input(|i| i.any_touches())
            && app.edit.is_none()
            && app.painter.is_none()
            && app.cursor() != *c
        {
            app.drag = Drag::Finger(p, app.view().scroll, *c, false);
            return;
        }
        press(app, g, hit, p, m);
        return;
    }
    if app.drag == Drag::None {
        return;
    }
    if !down {
        let d = std::mem::take(&mut app.drag);
        if let Drag::Finger(at, _, c, moved) = d {
            if !moved {
                press(app, g, &Hit::Cell(c), at, m);
                app.drag = Drag::None;
            }
            return;
        }
        return finish(app, d);
    }
    drag(app, ctx, g, p);
}

fn press(app: &mut App, g: &Geo, hit: &Hit, p: Pos2, m: egui::Modifiers) {
    let scroll_bar = matches!(hit, Hit::BarV | Hit::BarH);
    if app.edit.is_some() && !scroll_bar {
        if app.can_point() {
            let (a, b) = match hit {
                Hit::Cell(c) if m.shift => (app.edit.as_ref().and_then(|e| e.point_sel).map_or(*c, |s| s.0), *c),
                Hit::Cell(c) => (*c, *c),
                Hit::Col(c) => (Pos::new(0, *c), Pos::new(MAX_ROWS - 1, *c)),
                Hit::Row(r) => (Pos::new(*r, 0), Pos::new(*r, MAX_COLS - 1)),
                _ => return,
            };
            app.point_at(a, b);
            app.drag = if matches!(hit, Hit::Cell(_)) { Drag::Point(a) } else { Drag::None };
            return;
        }
        if !app.commit() {
            return;
        }
    }
    if !matches!(hit, Hit::Chart(_) | Hit::ChartCorner(_)) && !scroll_bar {
        app.chart = None;
    }
    match hit {
        Hit::Cell(c) => {
            if let Some(st) = app.painter.take() {
                app.select(*c);
                app.restyle(|_, s| *s = (*st).clone());
                return;
            }
            if m.shift {
                app.view().sel.head = *c;
            } else if m.command {
                let r = app.ranges();
                app.view().sel = Sel { anchor: *c, head: *c, extra: r };
            } else {
                app.select(*c);
                app.reveal = false;
            }
            app.drag = Drag::Select;
        }
        Hit::Corner => app.select_range(Range::new(Pos::default(), Pos::new(MAX_ROWS - 1, MAX_COLS - 1))),
        Hit::Col(c) => {
            let from = if m.shift { app.cursor().col } else { *c };
            app.select_range(Range::new(Pos::new(0, from), Pos::new(MAX_ROWS - 1, *c)));
            app.drag = Drag::Cols(from);
        }
        Hit::Row(r) => {
            let from = if m.shift { app.cursor().row } else { *r };
            app.select_range(Range::new(Pos::new(from, 0), Pos::new(*r, MAX_COLS - 1)));
            app.drag = Drag::Rows(from);
        }
        Hit::ColEdge(c) => {
            let w = g.cols.size(*c) as f32;
            app.drag = Drag::SizeCol(*c, w, p.x, w);
        }
        Hit::RowEdge(r) => {
            let h = g.rows.size(*r) as f32;
            app.drag = Drag::SizeRow(*r, h, p.y, h);
        }
        Hit::Handle => {
            let r = app.range();
            app.drag = Drag::Fill(r, r);
        }
        Hit::FilterButton(c) => {
            let row = app.sheet().filter.as_ref().map_or(0, |f| f.range.start.row);
            let r = g.rect(Range::cell(Pos::new(row, *c)));
            dialogs::open_filter(app, *c, r.left_bottom());
        }
        Hit::ListButton => dialogs::open_list(app),
        Hit::Chart(id) => {
            app.chart = Some(*id);
            if let Some(c) = app.sheet().charts.iter().find(|c| c.id == *id) {
                app.drag = Drag::ChartMove(*id, p - g.chart_rect(c).min, (c.x, c.y));
            }
        }
        Hit::ChartCorner(id) => {
            if let Some(c) = app.sheet().charts.iter().find(|c| c.id == *id) {
                app.drag = Drag::ChartSize(*id, c.w, c.h);
            }
        }
        Hit::BarV | Hit::BarH => {
            let v = *hit == Hit::BarV;
            let (_, t) = thumb(app, g, v);
            let (at, lo, hi) = if v { (p.y, t.min.y, t.max.y) } else { (p.x, t.min.x, t.max.x) };
            // A click beside the thumb centres it there.
            let grab = if at >= lo && at <= hi { at - lo } else { (hi - lo) / 2.0 };
            app.drag = if v { Drag::ScrollV(grab) } else { Drag::ScrollH(grab) };
        }
        Hit::None => {}
    }
}

fn drag(app: &mut App, ctx: &egui::Context, g: &Geo, p: Pos2) {
    // Dragging past an edge scrolls.
    if matches!(app.drag, Drag::Select | Drag::Point(_) | Drag::Fill(..) | Drag::Rows(_) | Drag::Cols(_)) {
        let dt = ctx.input(|i| i.stable_dt).min(0.05) as f64;
        let over = |v: f32, a: f32, b: f32| if v > b { v - b } else if v < a { v - a } else { 0.0 } as f64;
        let mut d = (over(p.x, g.body.min.x, g.body.max.x), over(p.y, g.body.min.y, g.body.max.y));
        if matches!(app.drag, Drag::Rows(_)) {
            d.0 = 0.0;
        }
        if matches!(app.drag, Drag::Cols(_)) {
            d.1 = 0.0;
        }
        if d != (0.0, 0.0) {
            let v = app.view();
            v.scroll.0 = (v.scroll.0 + d.0 * dt * 15.0).max(0.0);
            v.scroll.1 = (v.scroll.1 + d.1 * dt * 15.0).max(0.0);
            ctx.request_repaint();
        }
    }
    let q = g.body.shrink(1.0).clamp(p);
    let cell = Pos::new(g.row_at(q.y), g.col_at(q.x));
    let z = g.z as f32;
    match app.drag.clone() {
        Drag::Select => app.view().sel.head = cell,
        Drag::Point(a) => app.point_at(a, cell),
        Drag::Rows(a) => app.select_range(Range::new(Pos::new(a, 0), Pos::new(cell.row, MAX_COLS - 1))),
        Drag::Cols(a) => app.select_range(Range::new(Pos::new(0, a), Pos::new(MAX_ROWS - 1, cell.col))),
        Drag::SizeCol(c, w, x, _) => app.drag = Drag::SizeCol(c, w, x, (w + (p.x - x) / z).clamp(0.0, 2000.0)),
        Drag::SizeRow(r, h, y, _) => app.drag = Drag::SizeRow(r, h, y, (h + (p.y - y) / z).clamp(0.0, 1000.0)),
        Drag::Fill(src, _) => {
            // Extend along the axis on which the pointer is farther away.
            let dr = (cell.row as i64 - src.end.row as i64).max(src.start.row as i64 - cell.row as i64);
            let dc = (cell.col as i64 - src.end.col as i64).max(src.start.col as i64 - cell.col as i64);
            let to = if dr <= 0 && dc <= 0 {
                src
            } else if dr as f32 * DEFAULT_ROW_H >= dc as f32 * DEFAULT_COL_W {
                src.union(&Range::cell(Pos::new(cell.row, src.start.col)))
            } else {
                src.union(&Range::cell(Pos::new(src.start.row, cell.col)))
            };
            app.drag = Drag::Fill(src, to);
        }
        Drag::ChartMove(id, grab, _) => {
            let o = p - grab - g.body.min.to_vec2();
            let at = ((o.x / z) as f64 + g.scroll.0, (o.y / z) as f64 + g.scroll.1);
            app.drag = Drag::ChartMove(id, grab, (at.0.max(0.0), at.1.max(0.0)));
        }
        Drag::ChartSize(id, ..) => {
            if let Some(c) = app.sheet().charts.iter().find(|c| c.id == id) {
                let d = (p - g.chart_rect(c).min) / z;
                app.drag = Drag::ChartSize(id, d.x.max(200.0), d.y.max(130.0));
            }
        }
        Drag::ScrollV(grab) | Drag::ScrollH(grab) => {
            let v = matches!(app.drag, Drag::ScrollV(_));
            let (track, t) = thumb(app, g, v);
            let (total, view) = extent(app, g, v);
            let (at, len, size) =
                if v { (p.y - track.min.y, track.height(), t.height()) } else { (p.x - track.min.x, track.width(), t.width()) };
            let f = ((at - grab) / (len - size).max(1.0)).clamp(0.0, 1.0) as f64;
            let s = &mut app.view().scroll;
            *(if v { &mut s.1 } else { &mut s.0 }) = f * (total - view);
        }
        Drag::Finger(from, scroll, c, moved) => {
            if moved || p.distance(from) > 8.0 {
                app.view().scroll = ((scroll.0 - ((p.x - from.x) / z) as f64).max(0.0), (scroll.1 - ((p.y - from.y) / z) as f64).max(0.0));
                app.drag = Drag::Finger(from, scroll, c, true);
            }
        }
        Drag::None => {}
    }
}

fn finish(app: &mut App, d: Drag) {
    let sel = app.range();
    match d {
        Drag::SizeCol(c, w, _, n) if w != n => {
            let many = sel.full_cols() && sel.contains(Pos::new(0, c));
            app.on_sheet(|s| {
                for i in if many { sel.start.col..=sel.end.col } else { c..=c } {
                    if n < 3.0 {
                        s.hidden_cols.insert(i);
                    } else {
                        s.hidden_cols.remove(&i);
                        s.col_w.insert(i, n.round());
                    }
                }
            });
        }
        Drag::SizeRow(r, h, _, n) if h != n => {
            let many = sel.full_rows() && sel.contains(Pos::new(r, 0));
            app.on_sheet(|s| {
                for i in if many { sel.start.row..=sel.end.row.min(sel.start.row + 100_000) } else { r..=r } {
                    if n < 3.0 {
                        s.hidden_rows.insert(i);
                    } else {
                        s.hidden_rows.remove(&i);
                        s.row_h.insert(i, n.round());
                    }
                }
            });
        }
        Drag::Fill(a, b) if a != b => app.fill(a, b, false),
        Drag::ChartMove(id, _, (x, y)) => {
            if app.sheet().charts.iter().any(|c| c.id == id && (c.x - x).abs() + (c.y - y).abs() > 1.0) {
                app.on_sheet(|s| s.charts.iter_mut().filter(|c| c.id == id).for_each(|c| (c.x, c.y) = (x, y)));
            }
        }
        Drag::ChartSize(id, w, h) => {
            if app.sheet().charts.iter().any(|c| c.id == id && (c.w, c.h) != (w, h)) {
                app.on_sheet(|s| s.charts.iter_mut().filter(|c| c.id == id).for_each(|c| (c.w, c.h) = (w, h)));
            }
        }
        _ => {}
    }
}

/// Double click on the fill handle: fill as far as the neighbouring column goes.
fn fill_down(app: &mut App) {
    let r = app.range();
    let s = app.sheet();
    let full = |row: u32, col: u32| *s.content(Pos::new(row, col)) != Content::Empty;
    for col in [r.start.col.checked_sub(1), Some(r.end.col + 1)].into_iter().flatten() {
        let mut end = r.end.row;
        while end + 1 < MAX_ROWS && full(end + 1, col) {
            end += 1;
        }
        if end > r.end.row {
            return app.fill(r, Range { end: Pos::new(end, r.end.col), ..r }, false);
        }
    }
}

// Drawing --------------------------------------------------------------------

struct CellDraw<'a> {
    value: &'a Value,
    style: &'a Style,
    look: &'a Look,
    rect: Rect,
    /// How far text may run over empty neighbours.
    room: Rect,
    back: Color32,
}

fn draw_text(p: &Painter, c: &CellDraw, th: &Theme, z: f32) {
    let shown = numfmt::format(c.value, &c.style.fmt);
    if shown.text.is_empty() {
        return;
    }
    let color = theme::readable(c.look.color.or(shown.color).or(c.style.color), c.back, th);
    let pad = 4.0 * z;
    let number = matches!(c.value, Value::Num(_));
    let wrap = c.style.wrap && !number;
    let width = if wrap { (c.rect.width() - 2.0 * pad).max(4.0) } else { f32::INFINITY };
    let mut text = shown.text;
    if !wrap && text.contains('\n') {
        text = text.replace('\n', " ");
    }
    // Very long text would cost layout time on every frame.
    if text.len() > 2000 {
        text = text.chars().take(2000).collect();
    }
    let lay = |t: &str| p.layout_job(text_job(t, c.style, c.look.bold, z, color, width));
    let mut g = lay(&text);
    let fit = c.rect.width() - pad;
    if number && g.size().x > fit {
        // Drop decimals of General numbers, then fall back to ####.
        let mut done = false;
        if let (Value::Num(n), true) = (c.value, c.style.fmt.eq_ignore_ascii_case("general")) {
            for d in (0..9).rev() {
                let t = numfmt::fixed(*n, d);
                let t = if *n < 0.0 { format!("-{t}") } else { t };
                let s = lay(&t);
                if s.size().x <= fit {
                    (g, done) = (s, true);
                    break;
                }
            }
        }
        if !done {
            let one = lay("#").size().x.max(1.0);
            g = lay(&"#".repeat(((fit / one) as usize).clamp(1, 60)));
        }
    }
    let s = g.size();
    let h = match (c.style.h, c.value) {
        (HAlign::Auto, Value::Num(_)) => HAlign::Right,
        (HAlign::Auto, Value::Bool(_) | Value::Err(_)) => HAlign::Center,
        (HAlign::Auto, _) => HAlign::Left,
        (h, _) => h,
    };
    let x = match h {
        HAlign::Right => c.rect.max.x - pad - s.x,
        HAlign::Center => c.rect.center().x - s.x / 2.0,
        _ => c.rect.min.x + pad,
    };
    let y = match c.style.v {
        VAlign::Top => c.rect.min.y + 1.0 * z,
        VAlign::Middle => c.rect.center().y - s.y / 2.0,
        VAlign::Bottom => (c.rect.max.y - 1.0 * z - s.y).max(c.rect.min.y),
    };
    let clip = if s.x + pad > c.rect.width() && !wrap { c.room } else { c.rect };
    p.with_clip_rect(p.clip_rect().intersect(clip)).galley(pos2(x, y), g, color);
}

/// The tiny chart of a cell, if it has one.
fn draw_spark(app: &App, p: &Painter, q: Pos, rect: Rect, th: &Theme, z: f32) -> bool {
    use crate::spark::{self, Kind};
    let s = app.sheet();
    let Some((n, kind)) = spark::of(&app.wb, &app.eng, s, q) else { return false };
    let c = s.style(q).color.map_or(th.accent, theme::rgb);
    let r = rect.shrink2(vec2(4.0, 3.0) * z);
    if r.width() < 2.0 || r.height() < 2.0 {
        return true;
    }
    let p = p.with_clip_rect(p.clip_rect().intersect(rect));
    let at = spark::places(&n, kind);
    let y = |v: f32| r.max.y - v * r.height();
    if kind == Kind::Line {
        let x = |i: usize| if n.len() == 1 { r.center().x } else { r.min.x + r.width() * i as f32 / (n.len() - 1) as f32 };
        let pts: Vec<Pos2> = at.iter().enumerate().map(|(i, v)| pos2(x(i), y(v.0))).collect();
        let last = pts[pts.len() - 1];
        if pts.len() > 1 {
            p.add(egui::Shape::line(pts, Stroke::new(1.5 * z.max(0.7), c)));
        }
        p.circle_filled(last, 2.2 * z.max(0.7), c);
    } else {
        let w = r.width() / n.len() as f32;
        let gap = if w > 4.0 { (w * 0.2).min(3.0 * z) } else { 0.0 };
        for (i, (low, high)) in at.iter().enumerate() {
            let x = r.min.x + w * i as f32;
            // Even a small value leaves a mark.
            let (top, foot) = (y(*high), y(*low));
            let bar = Rect::from_min_max(pos2(x + gap / 2.0, top.min(foot - 1.0)), pos2(x + w - gap / 2.0, foot));
            p.rect_filled(bar, 0, if n[i] < 0.0 { c.gamma_multiply(0.55) } else { c });
        }
    }
    true
}

fn paint(app: &App, ui: &egui::Ui, g: &Geo, th: &Theme) {
    let quads = [
        (false, false, Rect::from_min_max(g.split, g.body.max)),
        (true, false, Rect::from_min_max(pos2(g.split.x, g.body.min.y), pos2(g.body.max.x, g.split.y))),
        (false, true, Rect::from_min_max(pos2(g.body.min.x, g.split.y), pos2(g.split.x, g.body.max.y))),
        (true, true, Rect::from_min_max(g.body.min, g.split)),
    ];
    for (fr, fc, clip) in quads {
        if clip.width() > 0.0 && clip.height() > 0.0 {
            paint_quad(app, &ui.painter_at(clip), g, th, &g.list(false, fr), &g.list(true, fc), clip);
        }
    }
    let p = ui.painter_at(g.body);
    if g.freeze.1 > 0 {
        p.vline(g.split.x, g.body.y_range(), Stroke::new(1.5, th.muted));
    }
    if g.freeze.0 > 0 {
        p.hline(g.body.x_range(), g.split.y, Stroke::new(1.5, th.muted));
    }
}

fn paint_quad(app: &App, p: &Painter, g: &Geo, th: &Theme, rows: &[(u32, f32, f32)], cols: &[(u32, f32, f32)], clip: Rect) {
    let z = g.z as f32;
    let s = app.sheet();
    p.rect_filled(clip, 0, th.sheet);
    let (Some(r0), Some(r1), Some(c0), Some(c1)) = (rows.first(), rows.last(), cols.first(), cols.last()) else { return };
    if s.gridlines {
        let line = Stroke::new(1.0, th.grid);
        for (_, y, h) in rows {
            p.hline(clip.x_range(), y + h - 0.5, line);
        }
        for (_, x, w) in cols {
            p.vline(x + w - 0.5, clip.y_range(), line);
        }
    }
    let seen = Range { start: Pos::new(r0.0, c0.0), end: Pos::new(r1.0, c1.0) };
    let merges: Vec<Range> = s.merges.iter().copied().filter(|m| m.intersect(&seen).is_some()).collect();
    let editing = app.edit.as_ref().filter(|e| e.sheet == app.active).map(|e| e.pos);
    let back = |look: &Look, st: &Style| look.fill.or(st.fill).map_or(th.sheet, theme::rgb);
    let fill = |rect: Rect, look: &Look, st: &Style| {
        if look.fill.or(st.fill).is_some() {
            p.rect_filled(rect, 0, back(look, st));
        }
        if let Some((t, c)) = look.bar {
            let r = rect.shrink(2.0);
            let c = theme::rgb(c).gamma_multiply(if th.dark { 0.55 } else { 0.4 });
            p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * t, r.height())), 2, c);
        }
    };
    let look_at = |q: Pos, v: &Value| {
        if app.cache.cond.is_empty() { Look::default() } else { cond::look(&app.cache.cond, &app.wb, &app.eng, app.active, q, v) }
    };
    let mut lines: Vec<(Rect, Borders)> = vec![];
    for (row, y, h) in rows {
        // One pass collects the row, so that text can check its neighbours.
        let vals: Vec<Value> = cols.iter().map(|c| app.eng.value_in(&app.wb, s, Pos::new(*row, c.0))).collect();
        let merged = |q: Pos| merges.iter().any(|m| m.contains(q));
        let row_merged = merges.iter().any(|m| *row >= m.start.row && *row <= m.end.row);
        let mut todo = vec![];
        for (i, (col, x, w)) in cols.iter().enumerate() {
            let q = Pos::new(*row, *col);
            if row_merged && merged(q) {
                continue;
            }
            let st = s.style(q);
            let look = look_at(q, &vals[i]);
            let rect = Rect::from_min_size(pos2(*x, *y), vec2(*w, *h));
            fill(rect, &look, st);
            if st.borders != [None; 4] {
                lines.push((rect, st.borders));
            }
            if !vals[i].is_empty() && editing != Some(q) {
                todo.push((i, rect, look));
            }
        }
        for (i, rect, look) in todo {
            let q = Pos::new(*row, cols[i].0);
            let st = s.style(q);
            let mut room = rect;
            if matches!(vals[i], Value::Text(_)) && !st.wrap {
                if st.h != HAlign::Right {
                    let mut k = i + 1;
                    while k < cols.len() && vals[k].is_empty() && !(row_merged && merged(Pos::new(*row, cols[k].0))) {
                        room.max.x = cols[k].1 + cols[k].2;
                        k += 1;
                    }
                }
                if matches!(st.h, HAlign::Right | HAlign::Center) {
                    let mut k = i;
                    while k > 0 && vals[k - 1].is_empty() {
                        k -= 1;
                        room.min.x = cols[k].1;
                    }
                }
            }
            if !draw_spark(app, p, q, rect, th, z) {
                draw_text(p, &CellDraw { value: &vals[i], style: st, look: &look, rect, room, back: back(&look, st) }, th, z);
            }
        }
        // Text that starts left of the visible area and runs into it.
        if vals[0].is_empty() && c0.0 > g.freeze.1 && !(row_merged && merged(Pos::new(*row, c0.0))) {
            let lead = Range { start: Pos::new(*row, g.freeze.1.max(c0.0.saturating_sub(30))), end: Pos::new(*row, c0.0 - 1) };
            let from = lead.iter().rev_find(|q| !app.eng.value_in(&app.wb, s, *q).is_empty());
            if let Some(q) = from {
                let v = app.eng.value_in(&app.wb, s, q);
                let st = s.style(q);
                if matches!(v, Value::Text(_)) && !st.wrap && matches!(st.h, HAlign::Auto | HAlign::Left) && !merged(q) {
                    let rect = g.rect(Range::cell(q));
                    let k = vals.iter().position(|v| !v.is_empty()).unwrap_or(cols.len()) - 1;
                    let room = Rect::from_min_max(rect.min, pos2(cols[k].1 + cols[k].2, rect.max.y));
                    draw_text(p, &CellDraw { value: &v, style: st, look: &Look::default(), rect, room, back: th.sheet }, th, z);
                }
            }
        }
    }
    for m in &merges {
        let rect = g.rect(*m);
        let st = s.style(m.start);
        let v = app.eng.value_in(&app.wb, s, m.start);
        let look = look_at(m.start, &v);
        p.rect_filled(rect.with_max_x(rect.max.x - 1.0).with_max_y(rect.max.y - 1.0), 0, th.sheet);
        fill(rect, &look, st);
        if editing != Some(m.start) && !draw_spark(app, p, m.start, rect, th, z) {
            draw_text(p, &CellDraw { value: &v, style: st, look: &look, rect, room: rect, back: back(&look, st) }, th, z);
        }
        if st.borders != [None; 4] {
            lines.push((rect, st.borders));
        }
    }
    for (r, b) in lines {
        let r = r.translate(vec2(-0.5, -0.5));
        for (i, b) in b.iter().enumerate() {
            let Some(b) = b else { continue };
            // Black borders must show on the dark sheet too.
            let c = if th.dark && b.color.iter().all(|c| *c < 70) { th.text } else { theme::rgb(b.color) };
            let st = Stroke::new(if b.thick { 2.0 } else { 1.0 } * z.max(1.0), c);
            match i {
                0 => p.hline(r.x_range(), r.min.y, st),
                1 => p.vline(r.max.x, r.y_range(), st),
                2 => p.hline(r.x_range(), r.max.y, st),
                _ => p.vline(r.min.x, r.y_range(), st),
            };
        }
    }
    for (q, _) in s.notes.iter().filter(|(q, _)| seen.contains(**q)) {
        let r = g.rect(s.merge_at(*q).unwrap_or(Range::cell(*q)));
        let k = 7.0 * z;
        let c = r.right_top() - vec2(1.0, 0.0);
        p.add(Shape::convex_polygon(vec![c, c - vec2(k, 0.0), c + vec2(0.0, k)], Color32::from_rgb(220, 60, 61), Stroke::NONE));
    }
    if let Some(f) = &s.filter {
        for c in f.range.start.col..=f.range.end.col.min(c1.0) {
            let q = Pos::new(f.range.start.row, c);
            if !seen.contains(q) {
                continue;
            }
            let r = filter_button(g, q);
            let on = f.excluded.get(&c).is_some_and(|x| !x.is_empty());
            p.rect(r, 3, if on { th.accent } else { th.chrome }, Stroke::new(1.0, th.line), StrokeKind::Inside);
            arrow(p, r, if on { th.sheet } else { th.muted });
        }
    }

    // Selection
    let multi = app.ranges();
    let cur = s.merge_at(app.cursor()).unwrap_or(Range::cell(app.cursor()));
    let tint = th.accent.gamma_multiply(if th.dark { 0.16 } else { 0.10 });
    let limit = clip.expand(4.0);
    for r in &multi {
        let mut q = g.rect(*r);
        if multi.len() == 1 {
            let [a, b, c, d] = app.motion.outline.map(|v| v as f32 * z);
            q = Rect::from_min_max(q.min + vec2(a, b), q.max + vec2(c, d));
        }
        let q = q.intersect(limit);
        if !q.is_positive() || app.chart.is_some() {
            continue;
        }
        if *r != cur {
            // The active cell stays clear.
            let c = g.rect(cur).intersect(q);
            if c.is_positive() {
                for x in [
                    Rect::from_min_max(q.min, pos2(q.max.x, c.min.y)),
                    Rect::from_min_max(pos2(q.min.x, c.max.y), q.max),
                    Rect::from_min_max(pos2(q.min.x, c.min.y), pos2(c.min.x, c.max.y)),
                    Rect::from_min_max(pos2(c.max.x, c.min.y), pos2(q.max.x, c.max.y)),
                ] {
                    if x.is_positive() {
                        p.rect_filled(x, 0, tint);
                    }
                }
            } else {
                p.rect_filled(q, 0, tint);
            }
        }
        if multi.len() == 1 && editing.is_none() {
            p.rect_stroke(q, 0, Stroke::new(2.0, th.accent), StrokeKind::Inside);
            let h = Rect::from_center_size(q.max - vec2(1.0, 1.0), vec2(8.0, 8.0));
            p.rect(h, 1, th.accent, Stroke::new(1.0, th.sheet), StrokeKind::Outside);
        }
    }
    if (multi.len() > 1 || !cur.is_cell() && multi[0] != cur) && app.chart.is_none() || multi.len() == 1 && multi[0] != cur {
        p.rect_stroke(g.rect(cur).intersect(limit), 0, Stroke::new(1.0, th.accent), StrokeKind::Inside);
    }
    if app.ants
        && let Some(c) = app.clip.as_ref().filter(|c| c.sheet == app.active)
    {
        let q = g.rect(c.range).intersect(limit).shrink(1.0);
        if q.is_positive() {
            let pts = [q.left_top(), q.right_top(), q.right_bottom(), q.left_bottom(), q.left_top()];
            let at = if app.motion.on { (app.now * 18.0 % 9.0) as f32 } else { 0.0 };
            p.extend(Shape::dashed_line_with_offset(&pts, Stroke::new(2.0, th.text), &[5.0], &[4.0], at));
        }
    }
    if let Drag::Fill(_, to) = app.drag {
        p.rect_stroke(g.rect(to).intersect(limit), 0, Stroke::new(1.5, th.muted), StrokeKind::Inside);
    }
    for (r, c) in editor::marks(app, th.dark) {
        let q = g.rect(r).intersect(limit);
        if q.is_positive() {
            p.rect(q, 0, c.gamma_multiply(0.10), Stroke::new(2.0, c), StrokeKind::Inside);
        }
    }
    if app.edit.is_none() && has_list(app) && seen.contains(app.cursor()) {
        let r = list_button(g, app.cursor());
        p.rect(r, 3, th.chrome, Stroke::new(1.0, th.line), StrokeKind::Inside);
        arrow(p, r, th.text);
    }
}

fn arrow(p: &Painter, r: Rect, c: Color32) {
    let (o, k) = (r.center(), (r.width() * 0.22).min(5.0));
    p.add(Shape::convex_polygon(vec![o + vec2(-k, -k * 0.5), o + vec2(k, -k * 0.5), o + vec2(0.0, k * 0.7)], c, Stroke::NONE));
}

trait RevFind: Iterator<Item = Pos> + Sized {
    fn rev_find(self, f: impl Fn(&Pos) -> bool) -> Option<Pos> {
        self.filter(f).last()
    }
}
impl<T: Iterator<Item = Pos>> RevFind for T {}

fn paint_charts(app: &mut App, ui: &egui::Ui, g: &Geo, th: &Theme, pointer: Option<Pos2>, hit: &Hit) {
    let area = Rect::from_min_max(g.split, g.body.max);
    let p = ui.painter_at(area);
    let mut tip = vec![];
    let mut motion = std::mem::take(&mut app.motion);
    for c in &app.sheet().charts {
        let mut c = c.clone();
        match app.drag {
            Drag::ChartMove(id, _, (x, y)) if id == c.id => (c.x, c.y) = (x, y),
            Drag::ChartSize(id, w, h) if id == c.id => (c.w, c.h) = (w, h),
            _ => {}
        }
        let r = g.chart_rect(&c);
        if !r.intersects(area) {
            continue;
        }
        let mut d = charts::data(&app.wb, &app.eng, &c);
        motion.chart((app.active, c.id), &mut d, app.now);
        let over = pointer.filter(|_| *hit == Hit::Chart(c.id) && app.drag == Drag::None);
        let t = charts::draw(&p, r, &c, &d, th.dark, g.z as f32, over);
        if !t.is_empty() {
            tip = t;
        }
        if app.chart == Some(c.id) {
            p.rect_stroke(r, 6, Stroke::new(2.0, th.accent), StrokeKind::Outside);
            p.rect(Rect::from_center_size(r.max, vec2(9.0, 9.0)), 2, th.accent, Stroke::new(1.0, th.sheet), StrokeKind::Outside);
        }
    }
    app.motion = motion;
    if let (Some(at), false) = (pointer, tip.is_empty()) {
        egui::Area::new(Id::unique("chart_tip"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(at + vec2(14.0, 14.0))
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).inner_margin(6).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (c, t) in tip {
                        ui.horizontal(|ui| {
                            if let Some(c) = c {
                                let (r, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
                                ui.painter().rect_filled(r, 2, c);
                            }
                            ui.add(egui::Label::new(t).extend());
                        });
                    }
                });
            });
    }
}

fn paint_headers(app: &App, ui: &egui::Ui, g: &Geo, th: &Theme) {
    let z = g.z as f32;
    let sel = app.ranges();
    let top = Rect::from_min_max(g.full.min, pos2(g.body.max.x, g.body.min.y));
    let left = Rect::from_min_max(pos2(g.full.min.x, g.body.min.y), pos2(g.body.min.x, g.body.max.y));
    let line = Stroke::new(1.0, th.line);
    let p = ui.painter_at(g.full);
    p.rect_filled(top, 0, th.chrome);
    p.rect_filled(left, 0, th.chrome);
    let font = |b| FontId::new(12.5 * z, theme::family(b, false));
    let label = |p: &Painter, r: Rect, t: String, on: bool, full: bool| {
        if on {
            p.rect_filled(r, 0, if full { th.accent } else { th.header_on });
        }
        let c = if full { th.sheet } else if on { th.text } else { th.muted };
        p.text(r.center(), Align2::CENTER_CENTER, t, font(full), c);
    };
    for frozen in [false, true] {
        let clip = if frozen { g.body.min.x..=g.split.x } else { g.split.x..=g.body.max.x };
        let q = ui.painter_at(Rect::from_x_y_ranges(clip, top.y_range()));
        for (c, x, w) in g.list(true, frozen) {
            let r = Rect::from_min_size(pos2(x, top.min.y), vec2(w, top.height()));
            let hits = |s: &&Range| c >= s.start.col && c <= s.end.col;
            let (on, full) = (sel.iter().any(|s| hits(&s)), sel.iter().any(|s| hits(&s) && s.full_cols()));
            label(&q, r, col_name(c), on, full);
            q.vline(r.max.x - 0.5, r.y_range(), line);
        }
        let clip = if frozen { g.body.min.y..=g.split.y } else { g.split.y..=g.body.max.y };
        let q = ui.painter_at(Rect::from_x_y_ranges(left.x_range(), clip));
        for (i, y, h) in g.list(false, frozen) {
            let r = Rect::from_min_size(pos2(left.min.x, y), vec2(left.width(), h));
            let hits = |s: &&Range| i >= s.start.row && i <= s.end.row;
            let (on, full) = (sel.iter().any(|s| hits(&s)), sel.iter().any(|s| hits(&s) && s.full_rows()));
            label(&q, r, (i + 1).to_string(), on, full);
            q.hline(r.x_range(), r.max.y - 0.5, line);
        }
    }
    p.hline(top.x_range(), top.max.y - 0.5, line);
    p.vline(left.max.x - 0.5, g.full.min.y..=left.max.y, line);
    let k = 9.0 * z;
    let c = pos2(g.body.min.x - 5.0, g.body.min.y - 5.0);
    p.add(Shape::convex_polygon(vec![c, c - vec2(k, 0.0), c - vec2(0.0, k)], th.line, Stroke::NONE));
    // Guide line and size while a line is being resized.
    let tag = |at: Pos2, t: String| {
        let f = p.layout_no_wrap(t, FontId::proportional(12.0), th.sheet);
        let r = Rect::from_min_size(at, f.size() + vec2(10.0, 4.0));
        p.rect_filled(r, 3, th.text);
        p.galley(r.min + vec2(5.0, 2.0), f, th.sheet);
    };
    match app.drag {
        Drag::SizeCol(c, _, _, n) => {
            let x = g.x(c) + n * z;
            p.vline(x, g.full.min.y..=g.body.max.y, Stroke::new(1.5, th.accent));
            tag(pos2(x + 6.0, g.body.min.y + 4.0), if n < 3.0 { "Hide".into() } else { format!("{n:.0} px") });
        }
        Drag::SizeRow(r, _, _, n) => {
            let y = g.y(r) + n * z;
            p.hline(g.full.min.x..=g.body.max.x, y, Stroke::new(1.5, th.accent));
            tag(pos2(g.body.min.x + 4.0, y + 6.0), if n < 3.0 { "Hide".into() } else { format!("{n:.0} px") });
        }
        _ => {}
    }
}

fn paint_bars(app: &App, ui: &egui::Ui, g: &Geo, th: &Theme) {
    let p = ui.painter_at(g.full);
    p.rect_filled(Rect::from_min_max(pos2(g.body.max.x, g.full.min.y), g.full.max), 0, th.chrome);
    p.rect_filled(Rect::from_min_max(pos2(g.full.min.x, g.body.max.y), g.full.max), 0, th.chrome);
    let at = ui.ctx().input(|i| i.pointer.latest_pos());
    for v in [true, false] {
        let (_, t) = thumb(app, g, v);
        let hot = at.is_some_and(|a| t.contains(a)) || matches!((&app.drag, v), (Drag::ScrollV(_), true) | (Drag::ScrollH(_), false));
        p.rect_filled(t.shrink(3.0), 4, if hot { th.muted } else { th.line });
    }
}
