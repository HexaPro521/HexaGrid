//! Writer for Office Open XML workbooks.

use crate::engine::Engine;
use crate::formula::{self, Expr, Tok};
use crate::model::*;
use rust_xlsxwriter as x;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use x::{Color, Format, FormatAlign, FormatBorder, FormatUnderline};

fn rgb(c: Rgb) -> Color {
    Color::RGB((c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32)
}

fn format(s: &Style) -> Format {
    let mut f = Format::new().set_font_size(s.size as f64 / 10.0);
    if s.fmt != "General" {
        f = f.set_num_format(&s.fmt);
    }
    if s.bold {
        f = f.set_bold();
    }
    if s.italic {
        f = f.set_italic();
    }
    if s.underline {
        f = f.set_underline(FormatUnderline::Single);
    }
    if s.strike {
        f = f.set_font_strikethrough();
    }
    if s.wrap {
        f = f.set_text_wrap();
    }
    if let Some(c) = s.color {
        f = f.set_font_color(rgb(c));
    }
    if let Some(c) = s.fill {
        f = f.set_background_color(rgb(c));
    }
    f = match s.h {
        HAlign::Auto => f,
        HAlign::Left => f.set_align(FormatAlign::Left),
        HAlign::Center => f.set_align(FormatAlign::Center),
        HAlign::Right => f.set_align(FormatAlign::Right),
    };
    f = match s.v {
        VAlign::Top => f.set_align(FormatAlign::Top),
        VAlign::Middle => f.set_align(FormatAlign::VerticalCenter),
        VAlign::Bottom => f,
    };
    let w = |b: Border| if b.thick { FormatBorder::Medium } else { FormatBorder::Thin };
    if let Some(b) = s.borders[0] {
        f = f.set_border_top(w(b)).set_border_top_color(rgb(b.color));
    }
    if let Some(b) = s.borders[1] {
        f = f.set_border_right(w(b)).set_border_right_color(rgb(b.color));
    }
    if let Some(b) = s.borders[2] {
        f = f.set_border_bottom(w(b)).set_border_bottom_color(rgb(b.color));
    }
    if let Some(b) = s.borders[3] {
        f = f.set_border_left(w(b)).set_border_left_color(rgb(b.color));
    }
    f
}

fn let_names(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Call(n, a) => {
            if n == "LET" {
                for p in a.chunks(2) {
                    if let [Expr::Name(n), _] = p {
                        out.push(n.to_lowercase());
                    }
                }
            }
            a.iter().for_each(|x| let_names(x, out));
        }
        Expr::Neg(a) | Expr::Pos(a) | Expr::Pct(a) => let_names(a, out),
        Expr::Bin(_, a, b) => {
            let_names(a, out);
            let_names(b, out);
        }
        _ => {}
    }
}

/// The form Excel stores: `A1#` and LET names have special spellings.
fn stored(f: &formula::Formula) -> String {
    let mut names = vec![];
    let_names(&f.ast, &mut names);
    let mut t = formula::rewrite(&f.text, |t| match t {
        Tok::Name(n) if names.contains(&n.to_lowercase()) => Some(format!("_xlpm.{n}")),
        _ => None,
    });
    let toks = formula::lex(&t);
    for w in toks.windows(2).rev() {
        if matches!(w[0].tok, Tok::Ref(_)) && w[1].tok == Tok::Hash {
            t = format!("{}ANCHORARRAY({}){}", &t[..w[0].start], &t[w[0].start..w[0].end], &t[w[1].end..]);
        }
    }
    t
}

pub fn write(wb: &Workbook, eng: &Engine, active: SheetId) -> Result<Vec<u8>, String> {
    build(wb, eng, active).map_err(|e| format!("Cannot create the .xlsx file: {e}"))
}

fn build(wb: &Workbook, eng: &Engine, active: SheetId) -> Result<Vec<u8>, x::XlsxError> {
    let mut out = x::Workbook::new();
    let mut fmts: HashMap<Arc<Style>, Format> = HashMap::new();
    let mut fmt = |s: &Arc<Style>| fmts.entry(s.clone()).or_insert_with(|| format(s)).clone();
    let sheet_name = |id: SheetId| wb.sheet(id).map_or(String::new(), |s| s.name.clone());
    for s in &wb.sheets {
        let w = out.add_worksheet();
        w.set_name(&s.name)?;
        w.set_default_row_height_pixels(DEFAULT_ROW_H as u32);
        if s.id == active {
            w.set_active(true);
        }
        for (c, v) in s.col_w.iter() {
            w.set_column_width_pixels(*c as u16, v.round() as u32)?;
        }
        let shown = (0..STD_COLS).filter(|c| !s.col_w.contains_key(c));
        for c in shown {
            w.set_column_width_pixels(c as u16, DEFAULT_COL_W as u32)?;
        }
        for (r, v) in s.row_h.iter() {
            w.set_row_height_pixels(*r, v.round() as u32)?;
        }
        for (c, st) in s.col_style.iter() {
            w.set_column_format(*c as u16, &fmt(st))?;
        }
        for (r, st) in s.row_style.iter() {
            w.set_row_format(*r, &fmt(st))?;
        }
        for c in s.hidden_cols.iter() {
            w.set_column_hidden(*c as u16)?;
        }
        // Merges go first, because they overwrite their cells.
        for m in &s.merges {
            let f = fmt(s.style(m.start));
            w.merge_range(m.start.row, m.start.col as u16, m.end.row, m.end.col as u16, "", &f)?;
        }
        for (p, c) in s.cells.iter() {
            if s.merge_at(*p).is_some_and(|m| m.start != *p) {
                continue;
            }
            let (r, k) = (p.row, p.col as u16);
            let f = fmt(s.style(*p));
            match &c.content {
                Content::Empty => {
                    w.write_blank(r, k, &f)?;
                }
                Content::Value(v) => write_value(w, r, k, v, &f)?,
                Content::Formula(x) if sparkline(w, wb, s, *p, x, eng)? => {
                    w.write_blank(r, k, &f)?;
                }
                Content::Formula(x) => {
                    let v = eng.value_in(wb, s, *p);
                    let e = x::Formula::new(stored(x)).set_result(match &v {
                        Value::Num(n) => n.to_string(),
                        v => v.plain(),
                    });
                    match eng.spill_range(s.id, *p) {
                        Some(sp) => {
                            w.write_dynamic_array_formula_with_format(r, k, sp.end.row, sp.end.col as u16, e, &f)?;
                            for q in sp.iter().filter(|q| q != p) {
                                write_value(w, q.row, q.col as u16, &eng.value_in(wb, s, q), &fmt(s.style(q)))?;
                            }
                        }
                        None => {
                            w.write_formula_with_format(r, k, e, &f)?;
                        }
                    }
                }
            }
        }
        for r in s.hidden_rows.iter() {
            w.set_row_hidden(*r)?;
        }
        if let Some(f) = &s.filter {
            let r = f.range;
            w.autofilter(r.start.row, r.start.col as u16, r.end.row, r.end.col as u16)?;
            for (c, ex) in f.excluded.iter().filter(|e| !e.1.is_empty()) {
                let mut cond = x::FilterCondition::new();
                let mut any = false;
                for t in crate::ops::filter_texts(wb, eng, s, f, *c).difference(ex) {
                    cond = if t.is_empty() { cond.add_list_blanks_filter() } else { cond.add_list_filter(t.as_str()) };
                    any = true;
                }
                if any {
                    w.filter_column(*c as u16, &cond)?;
                }
            }
            for r in s.filtered_rows.iter() {
                w.set_row_hidden(*r)?;
            }
        }
        if s.freeze != (0, 0) {
            w.set_freeze_panes(s.freeze.0, s.freeze.1 as u16)?;
        }
        w.set_screen_gridlines(s.gridlines);
        if let Some(c) = s.tab_color {
            w.set_tab_color(rgb(c));
        }
        for (p, n) in s.notes.iter() {
            w.insert_note(p.row, p.col as u16, &x::Note::new(n.to_string()).add_author_prefix(false))?;
        }
        for c in &s.cond {
            conditional(w, c)?;
        }
        for v in &s.validations {
            validation(w, v)?;
        }
        for c in &s.charts {
            chart(w, wb, eng, s, c, &sheet_name)?;
        }
    }
    let names: BTreeMap<_, _> = wb.names.iter().collect();
    for (n, f) in names {
        out.define_name(n.as_str(), &format!("={}", f.text))?;
    }
    out.save_to_buffer()
}

/// Tiny charts are something else than formulas in Excel. False for what is none or cannot be one there.
fn sparkline(w: &mut x::Worksheet, wb: &Workbook, s: &Sheet, p: Pos, f: &formula::Formula, eng: &Engine) -> Result<bool, x::XlsxError> {
    use crate::spark::{self, Kind};
    let Some(Expr::Ref(r)) = spark::args(f).map(|a| &a[0]) else { return Ok(false) };
    let Some((_, kind)) = spark::of(wb, eng, s, p) else { return Ok(false) };
    let g = r.range();
    if g.start.row != g.end.row && g.start.col != g.end.col || g.end.row - g.start.row > 100_000 {
        return Ok(false);
    }
    let sheet = r.sheet.as_deref().unwrap_or(&s.name);
    let color = s.style(p).color.unwrap_or(crate::ui::theme::SPARK);
    let mut k = x::Sparkline::new()
        .set_range((sheet, g.start.row, g.start.col as u16, g.end.row, g.end.col as u16))
        .set_sparkline_color(rgb(color))
        .set_type(match kind {
            Kind::Line => x::SparklineType::Line,
            Kind::Column => x::SparklineType::Column,
            Kind::WinLoss => x::SparklineType::WinLose,
        });
    if kind == Kind::Column {
        // Columns start at zero, as they do here.
        let (low, high) = spark::of(wb, eng, s, p).map_or((0.0, 0.0), |(n, _)| n.iter().fold((0.0f64, 0.0f64), |m, v| (m.0.min(*v), m.1.max(*v))));
        k = if low == 0.0 { k.set_custom_min(0.0) } else { k };
        k = if high == 0.0 && low < 0.0 { k.set_custom_max(0.0) } else { k };
    }
    w.add_sparkline(p.row, p.col as u16, &k)?;
    Ok(true)
}

fn write_value(w: &mut x::Worksheet, r: u32, c: u16, v: &Value, f: &Format) -> Result<(), x::XlsxError> {
    match v {
        Value::Empty => w.write_blank(r, c, f)?,
        Value::Num(n) => w.write_number_with_format(r, c, *n, f)?,
        Value::Text(t) => w.write_string_with_format(r, c, t.chars().take(32_767).collect::<String>(), f)?,
        Value::Bool(b) => w.write_boolean_with_format(r, c, *b, f)?,
        // Error constants are stored as formulas such as =#N/A.
        Value::Err(e) => w.write_formula_with_format(r, c, x::Formula::new(e.text()).set_result(e.text()), f)?,
    };
    Ok(())
}

fn conditional(w: &mut x::Worksheet, c: &CondFmt) -> Result<(), x::XlsxError> {
    use x::ConditionalFormatAverageRule as Avg;
    use x::ConditionalFormatCellRule as CellRule;
    let mut f = Format::new();
    if let Some(k) = c.fill {
        f = f.set_background_color(rgb(k));
    }
    if let Some(k) = c.color {
        f = f.set_font_color(rgb(k));
    }
    if c.bold {
        f = f.set_bold();
    }
    let (r0, c0, r1, c1) = (c.range.start.row, c.range.start.col as u16, c.range.end.row, c.range.end.col as u16);
    macro_rules! add {
        ($e:expr) => {
            w.add_conditional_format(r0, c0, r1, c1, &$e)?
        };
    }
    let cell = |r| x::ConditionalFormatCell::new().set_rule(r).set_format(f.clone());
    match &c.rule {
        Rule::Greater(a) => add!(cell(CellRule::GreaterThan(*a))),
        Rule::Less(a) => add!(cell(CellRule::LessThan(*a))),
        Rule::Between(a, b) => add!(cell(CellRule::Between(*a, *b))),
        Rule::Equal(t) => match t.parse::<f64>() {
            Ok(n) => add!(cell(CellRule::EqualTo(n))),
            Err(_) => {
                add!(x::ConditionalFormatCell::new().set_rule(CellRule::EqualTo(t.as_str())).set_format(f.clone()))
            }
        },
        Rule::Contains(t) => add!(
            x::ConditionalFormatText::new()
                .set_rule(x::ConditionalFormatTextRule::Contains(t.clone()))
                .set_format(f.clone())
        ),
        Rule::Duplicate => add!(x::ConditionalFormatDuplicate::new().set_format(f.clone())),
        Rule::Unique => add!(x::ConditionalFormatDuplicate::new().invert().set_format(f.clone())),
        Rule::Top(n) | Rule::Bottom(n) => {
            let k = (*n).clamp(1, 1000) as u16;
            let r = if matches!(c.rule, Rule::Top(_)) {
                x::ConditionalFormatTopRule::Top(k)
            } else {
                x::ConditionalFormatTopRule::Bottom(k)
            };
            add!(x::ConditionalFormatTop::new().set_rule(r).set_format(f.clone()))
        }
        Rule::AboveAverage => add!(x::ConditionalFormatAverage::new().set_rule(Avg::AboveAverage).set_format(f.clone())),
        Rule::BelowAverage => add!(x::ConditionalFormatAverage::new().set_rule(Avg::BelowAverage).set_format(f.clone())),
        Rule::Formula(t) => add!(x::ConditionalFormatFormula::new().set_rule(t.as_str()).set_format(f.clone())),
        Rule::Scale(k) if k.len() >= 3 => add!(
            x::ConditionalFormat3ColorScale::new()
                .set_minimum_color(rgb(k[0]))
                .set_midpoint_color(rgb(k[1]))
                .set_maximum_color(rgb(k[2]))
        ),
        Rule::Scale(k) if k.len() == 2 => add!(
            x::ConditionalFormat2ColorScale::new().set_minimum_color(rgb(k[0])).set_maximum_color(rgb(k[1]))
        ),
        Rule::Scale(_) => return Ok(()),
        Rule::DataBar(k) => add!(x::ConditionalFormatDataBar::new().set_fill_color(rgb(*k)).set_solid_fill(true)),
    };
    Ok(())
}

fn validation(w: &mut x::Worksheet, v: &Validation) -> Result<(), x::XlsxError> {
    use x::DataValidationRule::Between;
    let d = x::DataValidation::new();
    let int = |n: f64| n.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
    let d = match &v.kind {
        ValidKind::List(l) => d.allow_list_strings(l)?,
        ValidKind::ListRange(t) => d.allow_list_formula(x::Formula::new(t)),
        ValidKind::Whole(a, b) => d.allow_whole_number(Between(int(*a), int(*b))),
        ValidKind::Decimal(a, b) => d.allow_decimal_number(Between(*a, *b)),
        ValidKind::TextLength(a, b) => d.allow_text_length(Between(*a, *b)),
    };
    let r = v.range;
    w.add_data_validation(r.start.row, r.start.col as u16, r.end.row, r.end.col as u16, &d)?;
    Ok(())
}

fn chart(
    w: &mut x::Worksheet,
    wb: &Workbook,
    eng: &Engine,
    s: &Sheet,
    c: &Chart,
    name: &dyn Fn(SheetId) -> String,
) -> Result<(), x::XlsxError> {
    let mut k = x::Chart::new(match c.kind {
        ChartKind::Column => x::ChartType::Column,
        ChartKind::StackedColumn => x::ChartType::ColumnStacked,
        ChartKind::Bar => x::ChartType::Bar,
        ChartKind::Line => x::ChartType::Line,
        ChartKind::Area => x::ChartType::Area,
        ChartKind::Scatter => x::ChartType::Scatter,
        ChartKind::Pie => x::ChartType::Pie,
        ChartKind::Doughnut => x::ChartType::Doughnut,
    });
    let range = |(id, r): (SheetId, Range)| {
        // Whole columns are cut to the used area.
        let r = wb.sheet(id).and_then(|s| s.clip(r)).unwrap_or(r);
        x::ChartRange::new_from_range(&name(id), r.start.row, r.start.col as u16, r.end.row, r.end.col as u16)
    };
    for q in &c.series {
        let t = k.add_series();
        t.set_values(&range(q.vals));
        if let Some(r) = q.cats {
            t.set_categories(&range(r));
        }
        if let Some((id, p)) = q.name_ref {
            if !eng.value(wb, id, p).is_empty() {
                t.set_name(&range((id, Range::cell(p))));
            }
        } else if !q.name.is_empty() {
            t.set_name(q.name.as_str());
        }
    }
    if c.title.is_empty() {
        k.title().set_hidden();
    } else {
        k.title().set_name(c.title.as_str());
    }
    k.set_width(c.w.round() as u32).set_height(c.h.round() as u32);
    // Turn the pixel position into a cell and an offset.
    let split = |mut v: f64, size: &dyn Fn(u32) -> f32, max: u32| {
        let mut i = 0;
        while i < max - 1 && v >= size(i) as f64 {
            v -= size(i) as f64;
            i += 1;
        }
        (i, v.max(0.0) as u32)
    };
    let (row, dy) = split(c.y, &|r| s.row_height(r), MAX_ROWS);
    let (col, dx) = split(c.x, &|r| s.col_width(r), MAX_COLS);
    w.insert_chart_with_offset(row, col as u16, &k, dx, dy)?;
    Ok(())
}
