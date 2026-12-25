//! Chart data extraction and drawing.

use crate::engine::Engine;
use crate::model::*;
use crate::{numfmt, ops};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use std::f32::consts::TAU;

const LIGHT: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];
const DARK: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];

fn hex(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// Colours are assigned in a fixed order. Anything past the palette is grey.
fn hue(i: usize, dark: bool) -> Color32 {
    let p = if dark { &DARK } else { &LIGHT };
    p.get(i).map_or(Color32::from_gray(140), |c| hex(*c))
}

pub struct Data {
    pub cats: Vec<String>,
    pub xs: Vec<Option<f64>>,
    pub series: Vec<(String, Vec<Option<f64>>)>,
    fmt: String,
    /// Values on their way to new ones; empty when nothing moves.
    pub drawn: Vec<Vec<Option<f64>>>,
    /// How much of a new pie is there, from 0 to 1.
    pub grown: f32,
}

impl Data {
    /// Where the marks of a series are now.
    fn shown(&self, k: usize) -> &[Option<f64>] {
        self.drawn.get(k).unwrap_or(&self.series[k].1)
    }
}

/// Builds chart series from a selected table: titles in the first row,
/// labels in the first column.
pub fn series_from(wb: &Workbook, eng: &Engine, id: SheetId, r: Range, scatter: bool) -> Vec<Series> {
    let Some(s) = wb.sheet(id) else { return vec![] };
    let r = s.clip(r).unwrap_or(r);
    let header = ops::has_header(wb, eng, s, r);
    let top = r.start.row + header as u32;
    let labels = r.cols() > 1 && {
        let p = Pos::new(top, r.start.col);
        scatter
            || !matches!(eng.value_in(wb, s, p), Value::Num(_))
            || numfmt::is_date(&s.style(p).fmt)
            || header && eng.value_in(wb, s, r.start).is_empty()
    };
    let first = r.start.col + labels as u32;
    let col = |c| (id, Range::new(Pos::new(top, c), Pos::new(r.end.row, c)));
    (first..=r.end.col)
        .take(30)
        .map(|c| Series {
            name: if header { String::new() } else { format!("Series {}", c - first + 1) },
            name_ref: header.then(|| (id, Pos::new(r.start.row, c))),
            cats: labels.then(|| col(r.start.col)),
            vals: col(c),
        })
        .collect()
}

pub fn data(wb: &Workbook, eng: &Engine, c: &Chart) -> Data {
    let read = |(id, r): (SheetId, Range)| -> Vec<(Value, String)> {
        let Some(s) = wb.sheet(id) else { return vec![] };
        let r = if r.count() > 20_000 { s.clip(r).unwrap_or(r) } else { r };
        r.iter()
            .take(20_000)
            .filter(|p| !s.filtered_rows.contains(&p.row))
            .map(|p| {
                let v = eng.value_in(wb, s, p);
                let t = numfmt::format(&v, &s.style(p).fmt).text;
                (v, t)
            })
            .collect()
    };
    let num = |v: &Value| if let Value::Num(n) = v { Some(*n) } else { None };
    let series: Vec<_> = c
        .series
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let name = s.name_ref.map(|(id, p)| eng.value(wb, id, p).plain()).filter(|n| !n.is_empty());
            let name = name.or(Some(s.name.clone()).filter(|n| !n.is_empty())).unwrap_or(format!("Series {}", i + 1));
            (name, read(s.vals).iter().map(|v| num(&v.0)).collect::<Vec<_>>())
        })
        .collect();
    let n = series.iter().map(|s| s.1.len()).max().unwrap_or(0);
    let first = c.series.iter().find_map(|s| s.cats).map(read).unwrap_or_default();
    let cats = (0..n).map(|i| first.get(i).map_or((i + 1).to_string(), |v| v.1.clone())).collect();
    let xs = (0..n).map(|i| if first.is_empty() { Some(i as f64 + 1.0) } else { num(&first.get(i)?.0) }).collect();
    let fmt = c.series.first().and_then(|s| Some(wb.sheet(s.vals.0)?.style(s.vals.1.start).fmt.clone()));
    Data { cats, xs, series, fmt: fmt.unwrap_or("General".into()), drawn: vec![], grown: 1.0 }
}

/// Round tick values that cover `lo..hi`.
pub fn ticks(lo: f64, hi: f64, want: usize) -> Vec<f64> {
    let (lo, hi) = if hi > lo { (lo, hi) } else { (lo.min(0.0), lo.max(0.0) + ((lo == 0.0) as u8 as f64)) };
    let raw = (hi - lo) / want.max(1) as f64;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw * 0.999).unwrap_or(raw);
    let (a, b) = ((lo / step + 1e-9).floor() as i64, (hi / step - 1e-9).ceil() as i64);
    (a..=b).map(|i| i as f64 * step).collect()
}

fn short(n: f64, fmt: &str) -> String {
    if fmt != "General" {
        return numfmt::format(&Value::Num(n), fmt).text;
    }
    let a = n.abs();
    let (d, u) = if a >= 1e9 {
        (1e9, "B")
    } else if a >= 1e6 {
        (1e6, "M")
    } else if a >= 1e4 {
        (1e3, "K")
    } else {
        (1.0, "")
    };
    numfmt::general((n / d * 1e6).round() / 1e6) + u
}

struct Ink {
    text: Color32,
    soft: Color32,
    grid: Color32,
    axis: Color32,
    surface: Color32,
}

fn fit(p: &Painter, t: &str, w: f32, f: &FontId, c: Color32) -> std::sync::Arc<egui::Galley> {
    let mut j = egui::text::LayoutJob::simple_singleline(t.to_string(), f.clone(), c);
    j.wrap = egui::text::TextWrapping::truncate_at_width(w.max(8.0));
    p.layout_job(j)
}

/// Draws the chart and returns tooltip lines for the hovered mark.
pub fn draw(p: &Painter, rect: Rect, c: &Chart, d: &Data, dark: bool, zoom: f32, hover: Option<Pos2>) -> Vec<(Option<Color32>, String)> {
    let ink = if dark {
        Ink { text: hex(0xefefef), soft: hex(0x9c9c9c), grid: hex(0x303030), axis: hex(0x474747), surface: hex(0x191919) }
    } else {
        Ink { text: hex(0x191919), soft: hex(0x666666), grid: hex(0xe7e7e7), axis: hex(0xc2c2c2), surface: hex(0xffffff) }
    };
    p.rect(rect, CornerRadius::same(6), ink.surface, Stroke::new(1.0, ink.axis), StrokeKind::Inside);
    let small = FontId::proportional(11.0 * zoom);
    let mut area = rect.shrink(12.0 * zoom);
    if !c.title.is_empty() {
        let g = fit(p, &c.title, area.width(), &FontId::new(14.0 * zoom, super::theme::family(true, false)), ink.text);
        let h = g.size().y;
        p.galley(area.min, g, ink.text);
        area.min.y += h + 6.0 * zoom;
    }
    let pie = matches!(c.kind, ChartKind::Pie | ChartKind::Doughnut);
    let mut tip = vec![];
    if d.series.iter().all(|s| s.1.iter().all(|v| v.is_none())) {
        p.text(area.center(), Align2::CENTER_CENTER, "No numbers to show", small, ink.soft);
        return tip;
    }
    if pie {
        draw_pie(p, area, c, d, dark, zoom, hover, &ink, &small, &mut tip);
        return tip;
    }
    if d.series.len() > 1 {
        let (mut x, mut y) = (area.min.x, area.min.y);
        for (i, (name, _)) in d.series.iter().enumerate() {
            let g = fit(p, name, area.width() * 0.45, &small, ink.soft);
            let w = g.size().x + 16.0 * zoom;
            if x + w > area.max.x && x > area.min.x {
                x = area.min.x;
                y += 16.0 * zoom;
            }
            if y > area.min.y + 34.0 * zoom {
                break;
            }
            let h = g.size().y;
            p.rect_filled(Rect::from_min_size(pos2(x, y + h / 2.0 - 4.0 * zoom), vec2(8.0, 8.0) * zoom), CornerRadius::same(2), hue(i, dark));
            p.galley(pos2(x + 12.0 * zoom, y), g, ink.soft);
            x += w + 8.0 * zoom;
        }
        area.min.y = y + 20.0 * zoom;
    }
    let n = d.cats.len().max(1);
    let horizontal = c.kind == ChartKind::Bar;
    let stacked = c.kind == ChartKind::StackedColumn;
    let scatter = c.kind == ChartKind::Scatter;
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    if stacked {
        for i in 0..n {
            let v = d.series.iter().filter_map(|s| s.1.get(i).copied().flatten());
            let (pos, neg) = v.fold((0.0, 0.0), |a, v| if v > 0.0 { (a.0 + v, a.1) } else { (a.0, a.1 + v) });
            (lo, hi) = (lo.min(neg), hi.max(pos));
        }
    } else {
        for v in d.series.iter().flat_map(|s| s.1.iter().flatten()) {
            (lo, hi) = (lo.min(*v), hi.max(*v));
        }
    }
    // Lengths need a zero baseline; lines and points may zoom in.
    if !matches!(c.kind, ChartKind::Line | ChartKind::Scatter) || (lo > 0.0 && lo < hi * 0.5) {
        (lo, hi) = (lo.min(0.0), hi.max(0.0));
    }
    let len = if horizontal { area.width() } else { area.height() };
    let vt = ticks(lo, hi, (len / (if horizontal { 80.0 } else { 42.0 } * zoom)).clamp(2.0, 8.0) as usize);
    let (lo, hi) = (vt[0], vt[vt.len() - 1]);
    let lab: Vec<_> = vt.iter().map(|v| p.layout_no_wrap(short(*v, &d.fmt), small.clone(), ink.soft)).collect();
    let val_w = lab.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let cat_w = if horizontal {
        d.cats.iter().take(40).map(|t| p.layout_no_wrap(t.clone(), small.clone(), ink.soft).size().x).fold(0.0, f32::max).min(area.width() * 0.3)
    } else {
        val_w
    };
    let plot = Rect::from_min_max(pos2(area.min.x + cat_w + 8.0 * zoom, area.min.y + 6.0 * zoom), pos2(area.max.x - 6.0 * zoom, area.max.y - 18.0 * zoom));
    if plot.width() < 20.0 || plot.height() < 20.0 {
        return tip;
    }
    let at = |v: f64| {
        // Moving marks may come from outside the new axis.
        let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
        if horizontal { plot.min.x + t * plot.width() } else { plot.max.y - t * plot.height() }
    };
    for (v, g) in vt.iter().zip(lab) {
        let zero = *v == 0.0;
        let st = Stroke::new(1.0, if zero { ink.axis } else { ink.grid });
        let (s, y) = (g.size(), at(*v));
        if horizontal {
            p.vline(y, plot.y_range(), st);
            p.galley(pos2(y - s.x / 2.0, plot.max.y + 3.0 * zoom), g, ink.soft);
        } else {
            p.hline(plot.x_range(), y, st);
            p.galley(pos2(plot.min.x - s.x - 6.0 * zoom, y - s.y / 2.0), g, ink.soft);
        }
    }
    let inside = hover.filter(|h| plot.expand(4.0).contains(*h));
    if scatter {
        let xs: Vec<f64> = d.xs.iter().flatten().copied().collect();
        let (a, b) = xs.iter().fold((f64::MAX, f64::MIN), |r, x| (r.0.min(*x), r.1.max(*x)));
        if xs.is_empty() {
            return tip;
        }
        let xt = ticks(a, b, (plot.width() / (70.0 * zoom)).clamp(2.0, 8.0) as usize);
        let (a, b) = (xt[0], xt[xt.len() - 1]);
        let px = |x: f64| plot.min.x + ((x - a) / (b - a)) as f32 * plot.width();
        for x in xt {
            p.text(pos2(px(x), plot.max.y + 3.0 * zoom), Align2::CENTER_TOP, short(x, "General"), small.clone(), ink.soft);
        }
        let mut best = (14.0 * zoom, None);
        for (i, (name, v)) in d.series.iter().enumerate() {
            for ((x, y), now) in d.xs.iter().zip(v).zip(d.shown(i)) {
                let (Some(x), Some(y), Some(now)) = (x, y, now) else { continue };
                let q = pos2(px(*x), at(*now));
                p.circle(q, 4.0 * zoom, hue(i, dark), Stroke::new(1.5, ink.surface));
                if let Some(h) = inside
                    && h.distance(q) < best.0
                {
                    best = (h.distance(q), Some((q, i, name, *x, *y)));
                }
            }
        }
        if let Some((q, i, name, x, y)) = best.1 {
            p.circle_stroke(q, 6.5 * zoom, Stroke::new(2.0, hue(i, dark)));
            tip.push((Some(hue(i, dark)), format!("{name}: {}, {}", short(x, "General"), full(y, &d.fmt))));
        }
        return tip;
    }
    let span = if horizontal { plot.height() } else { plot.width() } / n as f32;
    let line = matches!(c.kind, ChartKind::Line | ChartKind::Area);
    let mid = |i: usize| (if horizontal { plot.min.y } else { plot.min.x }) + (i as f32 + 0.5) * span;
    // Category labels, thinned so that they never touch.
    let widest = d.cats.iter().take(200).map(|t| p.layout_no_wrap(t.clone(), small.clone(), ink.soft).size().x).fold(8.0, f32::max);
    let need = if horizontal { 14.0 * zoom } else { widest.min(90.0 * zoom) + 8.0 * zoom };
    let every = (need / span).ceil().max(1.0) as usize;
    for (i, t) in d.cats.iter().enumerate().step_by(every) {
        let w = if horizontal { cat_w } else { (span * every as f32 - 4.0).min(90.0 * zoom) };
        let g = fit(p, t, w, &small, ink.soft);
        let s = g.size();
        let q = if horizontal { pos2(plot.min.x - s.x - 6.0 * zoom, mid(i) - s.y / 2.0) } else { pos2(mid(i) - s.x / 2.0, plot.max.y + 3.0 * zoom) };
        p.galley(q, g, ink.soft);
    }
    let hot = inside.map(|h| ((if horizontal { h.y - plot.min.y } else { h.x - plot.min.x }) / span).clamp(0.0, n as f32 - 1.0) as usize);
    if let Some(i) = hot {
        if line {
            p.vline(mid(i), plot.y_range(), Stroke::new(1.0, ink.soft));
        } else {
            let r = if horizontal {
                Rect::from_min_size(pos2(plot.min.x, mid(i) - span / 2.0), vec2(plot.width(), span))
            } else {
                Rect::from_min_size(pos2(mid(i) - span / 2.0, plot.min.y), vec2(span, plot.height()))
            };
            p.rect_filled(r, CornerRadius::ZERO, ink.soft.gamma_multiply(0.12));
        }
        tip.push((None, d.cats[i].clone()));
        for (k, (name, v)) in d.series.iter().enumerate() {
            if let Some(v) = v.get(i).copied().flatten() {
                tip.push((Some(hue(k, dark)), format!("{name}: {}", full(v, &d.fmt))));
            }
        }
    }
    let base = at(0f64.clamp(lo, hi));
    if line {
        for k in 0..d.series.len() {
            let (v, col) = (d.shown(k), hue(k, dark));
            // Gaps in the data split the line.
            let pts: Vec<Option<Pos2>> = v.iter().enumerate().map(|(i, y)| y.map(|y| pos2(mid(i), at(y)))).collect();
            for run in pts.split(|q| q.is_none()) {
                let run: Vec<Pos2> = run.iter().flatten().copied().collect();
                if c.kind == ChartKind::Area {
                    for w in run.windows(2) {
                        let quad = vec![w[0], w[1], pos2(w[1].x, base), pos2(w[0].x, base)];
                        p.add(Shape::convex_polygon(quad, col.gamma_multiply(0.18), Stroke::NONE));
                    }
                }
                match run.len() {
                    0 => {}
                    1 => {
                        p.circle_filled(run[0], 4.0 * zoom, col);
                    }
                    _ => {
                        p.line(run, Stroke::new(2.0 * zoom, col));
                    }
                }
            }
            if let Some(Some(q)) = hot.and_then(|i| pts.get(i)) {
                p.circle(*q, 4.5 * zoom, col, Stroke::new(2.0, ink.surface));
            }
        }
        return tip;
    }
    let groups = if stacked { 1 } else { d.series.len() };
    let bar = ((span * 0.72) / groups as f32).min(48.0 * zoom);
    for i in 0..n {
        let (mut up, mut down) = (0.0, 0.0);
        for k in 0..d.series.len() {
            let Some(v) = d.shown(k).get(i).copied().flatten() else { continue };
            let (from, to) = if !stacked {
                (0f64.clamp(lo, hi), v)
            } else if v >= 0.0 {
                up += v;
                (up - v, up)
            } else {
                down += v;
                (down - v, down)
            };
            let off = mid(i) + (if stacked { 0.0 } else { k as f32 } - groups as f32 / 2.0) * bar;
            let gap = if bar > 4.0 { 1.0 } else { 0.0 };
            let (a, b) = (at(from), at(to));
            let r = if horizontal {
                Rect::from_two_pos(pos2(a, off + gap), pos2(b, off + bar - gap))
            } else {
                Rect::from_two_pos(pos2(off + gap, a), pos2(off + bar - gap, b))
            };
            let r = if stacked && r.height() > 3.0 { r.with_max_y(r.max.y - 1.0).with_min_y(r.min.y + 1.0) } else { r };
            let q = (3.0 * zoom).min(bar / 3.0) as u8;
            // Only the data end is rounded.
            let cr = match (horizontal, v >= 0.0, stacked) {
                (_, _, true) => CornerRadius::ZERO,
                (false, true, _) => CornerRadius { nw: q, ne: q, sw: 0, se: 0 },
                (false, false, _) => CornerRadius { nw: 0, ne: 0, sw: q, se: q },
                (true, true, _) => CornerRadius { nw: 0, ne: q, sw: 0, se: q },
                (true, false, _) => CornerRadius { nw: q, ne: 0, sw: q, se: 0 },
            };
            p.rect_filled(r, cr, hue(k, dark));
        }
    }
    tip
}

fn full(v: f64, fmt: &str) -> String {
    numfmt::format(&Value::Num(v), fmt).text
}

#[allow(clippy::too_many_arguments)]
fn draw_pie(p: &Painter, area: Rect, c: &Chart, d: &Data, dark: bool, zoom: f32, hover: Option<Pos2>, ink: &Ink, small: &FontId, tip: &mut Vec<(Option<Color32>, String)>) {
    // Name, value, and the value on its way there.
    let mut parts: Vec<(String, f64, f64)> = d
        .cats
        .iter()
        .zip(d.series[0].1.iter().zip(d.shown(0)))
        .filter_map(|(c, (v, now))| Some((c.clone(), v.filter(|v| *v > 0.0)?, now.unwrap_or(0.0).max(0.0))))
        .collect();
    if parts.len() > 8 {
        let rest = parts[7..].iter().fold((0.0, 0.0), |a, x| (a.0 + x.1, a.1 + x.2));
        parts.truncate(7);
        parts.push(("Other".into(), rest.0, rest.1));
    }
    let total: f64 = parts.iter().map(|x| x.1).sum();
    let moving: f64 = parts.iter().map(|x| x.2).sum();
    if total <= 0.0 {
        p.text(area.center(), Align2::CENTER_CENTER, "Needs positive numbers", small.clone(), ink.soft);
        return;
    }
    let legend = (area.width() * 0.4).min(170.0 * zoom);
    let r = ((area.width() - legend - 12.0 * zoom).min(area.height()) / 2.0).max(10.0);
    let o = pos2(area.min.x + r, area.center().y);
    let hole = if c.kind == ChartKind::Doughnut { r * 0.6 } else { 0.0 };
    let mut a = -TAU / 4.0;
    let mut y = area.center().y - parts.len() as f32 * 9.0 * zoom;
    for (i, (name, v, now)) in parts.iter().enumerate() {
        let part = if moving > 0.0 { now / moving } else { v / total };
        let sweep = part as f32 * TAU * d.grown;
        let col = hue(i, dark);
        let steps = (sweep / 0.04).ceil().max(1.0) as usize;
        let dir = |t: f32| vec2(t.cos(), t.sin());
        // Built from thin convex pieces, so any angle fills correctly.
        let mut m = egui::Mesh::default();
        for k in 0..=steps {
            let t = dir(a + sweep * k as f32 / steps as f32);
            m.colored_vertex(o + t * r, col);
            m.colored_vertex(o + t * hole, col);
            if k > 0 {
                let b = 2 * k as u32;
                m.add_triangle(b - 2, b - 1, b);
                m.add_triangle(b - 1, b, b + 1);
            }
        }
        p.add(Shape::mesh(m));
        if parts.len() > 1 {
            for t in [a, a + sweep] {
                p.line_segment([o + dir(t) * hole, o + dir(t) * r], Stroke::new(2.0, ink.surface));
            }
        }
        let share = format!("{:.0}%", v / total * 100.0);
        if let Some(h) = hover {
            let q = h - o;
            let t = (q.y.atan2(q.x) + TAU / 4.0).rem_euclid(TAU) - TAU / 4.0;
            if q.length() <= r && q.length() >= hole && t >= a && t < a + sweep {
                tip.push((Some(col), format!("{name}: {} ({share})", full(*v, &d.fmt))));
            }
        }
        a += sweep;
        let x = o.x + r + 14.0 * zoom;
        p.rect_filled(Rect::from_min_size(pos2(x, y + 4.0 * zoom), vec2(8.0, 8.0) * zoom), CornerRadius::same(2), col);
        let g = fit(p, &format!("{share}  {name}"), area.max.x - x - 14.0 * zoom, small, ink.text);
        p.galley(pos2(x + 13.0 * zoom, y), g, ink.text);
        y += 18.0 * zoom;
    }
}

/// The chart as an SVG picture for web pages and printing.
pub fn svg(wb: &Workbook, eng: &Engine, c: &Chart) -> String {
    let ctx = egui::Context::default();
    super::theme::setup(&ctx);
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(c.w, c.h));
    let d = data(wb, eng, c);
    let input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        draw(&ui.ctx().layer_painter(egui::LayerId::background()), rect, c, &d, false, 1.0, None);
    });
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">", c.w, c.h);
    out.textures_delta.clear();
    out.shapes.iter().for_each(|x| shape_svg(&x.shape, &mut s));
    s + "</svg>"
}

fn paint_attr(name: &str, c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 0 { format!(" {name}=\"none\"") } else { format!(" {name}=\"#{r:02x}{g:02x}{b:02x}\" {name}-opacity=\"{:.3}\"", a as f32 / 255.0) }
}

fn shape_svg(x: &Shape, s: &mut String) {
    let style = |fill, width: f32, line| format!("{}{} stroke-width=\"{width}\"", paint_attr("fill", fill), paint_attr("stroke", if width > 0.0 { line } else { Color32::TRANSPARENT }));
    let points = |p: &[Pos2]| p.iter().map(|p| format!("{:.1},{:.1}", p.x, p.y)).collect::<Vec<_>>().join(" ");
    match x {
        Shape::Vec(v) => v.iter().for_each(|x| shape_svg(x, s)),
        Shape::Circle(c) => s.push_str(&format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\"{}/>", c.center.x, c.center.y, c.radius, style(c.fill, c.stroke.width, c.stroke.color))),
        Shape::LineSegment { points: p, stroke } => s.push_str(&format!("<polyline points=\"{}\"{}/>", points(p), style(Color32::TRANSPARENT, stroke.width, stroke.color))),
        Shape::Path(p) => {
            let line = if let egui::epaint::ColorMode::Solid(c) = p.stroke.color { c } else { Color32::GRAY };
            let tag = if p.closed { "polygon" } else { "polyline" };
            s.push_str(&format!("<{tag} points=\"{}\"{}/>", points(&p.points), style(p.fill, p.stroke.width, line)));
        }
        Shape::Rect(r) => {
            let (q, k) = (r.rect, r.corner_radius);
            let (a, b, c, d) = (k.nw as f32, k.ne as f32, k.se as f32, k.sw as f32);
            s.push_str(&format!(
                "<path d=\"M{} {}H{}q{b} 0 {b} {b}V{}q0 {c} -{c} {c}H{}q-{d} 0 -{d} -{d}V{}q0 -{a} {a} -{a}Z\"{}/>",
                q.min.x + a, q.min.y, q.max.x - b, q.max.y - c, q.min.x + d, q.min.y + a,
                style(r.fill, r.stroke.width, r.stroke.color)
            ));
        }
        Shape::Text(t) => {
            let Some(f) = t.galley.job.sections.first().map(|x| &x.format) else { return };
            let bold = if f.font_id.family == egui::FontFamily::Proportional { "" } else { " font-weight=\"600\"" };
            for r in &t.galley.rows {
                let text: String = r.row.glyphs.iter().map(|g| g.chr).collect();
                let text = text.replace('&', "&amp;").replace('<', "&lt;");
                let y = t.pos.y + r.pos.y + r.row.size.y * 0.8;
                s.push_str(&format!("<text x=\"{:.1}\" y=\"{y:.1}\" font-size=\"{}\"{bold}{}>{text}</text>", t.pos.x + r.pos.x, f.font_id.size, paint_attr("fill", f.color)));
            }
        }
        Shape::Mesh(m) => {
            for t in m.indices.chunks(3) {
                let v = |i: usize| m.vertices[t[i] as usize];
                // A thin outline hides the seams between the pieces.
                s.push_str(&format!("<polygon points=\"{}\"{}/>", points(&[v(0).pos, v(1).pos, v(2).pos]), style(v(0).color, 0.6, v(0).color)));
            }
        }
        _ => {}
    }
}
