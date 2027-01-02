//! Opening and saving: native `.hexagrid`, CSV/TSV and HTML export.

use crate::cond;
use crate::engine::Engine;
use crate::formula::Formula;
use crate::model::*;
use crate::{numfmt, ops, xlsx_read, xlsx_write};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

/// The app's own file type. Older versions called it `.hexa`.
pub const EXT: &str = hexa_ui::GRID.ext;

#[derive(Debug)]
pub struct Loaded {
    pub wb: Workbook,
    /// Content of the file that this program cannot keep.
    pub warnings: Vec<String>,
    /// What stood between the values of a `.csv` file.
    pub separator: Option<u8>,
}

pub fn extension(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    read(path, &std::fs::read(path).map_err(|e| format!("Cannot read the file: {e}"))?)
}

/// Reads the content of a file. The name decides the format.
pub fn read(path: &Path, bytes: &[u8]) -> Result<Loaded, String> {
    let mut l = match extension(path).as_str() {
        "xlsx" | "xlsm" | "xltx" | "xltm" => xlsx_read::read(bytes)?,
        EXT | "hexa" => Loaded { wb: from_json(bytes)?, warnings: vec![], separator: None },
        e @ ("xls" | "xlsb" | "ods") => crate::old_read::read(e, bytes)?,
        "json" => Loaded { wb: records(bytes)?, warnings: vec![], separator: None },
        ext => {
            let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            let text = decode(bytes);
            let tsv = ext == "tsv" || ext == "tab";
            // Only a real one counts: a single column says nothing.
            let separator = (ext == "csv").then(|| sniff_delimiter(&text)).filter(|d| text.contains(*d as char));
            Loaded { wb: from_csv(&text, tsv, &name), warnings: vec![], separator }
        }
    };
    if l.wb.sheets.is_empty() {
        l.wb = Workbook::default();
    }
    Ok(l)
}

/// A list in JSON: each entry is a row, and the names of its parts are the columns.
fn records(b: &[u8]) -> Result<Workbook, String> {
    use serde_json::Value as J;
    let j: J = serde_json::from_str(&decode(b)).map_err(|e| format!("This is not valid JSON: {e}"))?;
    let rows = match j {
        J::Array(a) => a,
        // Often the list is inside of something: the longest one counts.
        J::Object(o) => match o.values().filter_map(J::as_array).max_by_key(|a| a.len()) {
            Some(a) => a.clone(),
            None => vec![J::Object(o)],
        },
        v => vec![v],
    };
    let mut wb = Workbook::default();
    let s = &mut wb.sheets[0];
    let value = |v: &J| match v {
        J::Null => None,
        J::Bool(b) => Some(Value::Bool(*b)),
        J::Number(n) => n.as_f64().map(Value::Num),
        J::String(t) => Some(Value::text(t)),
        v => Some(Value::text(v.to_string())),
    };
    let mut names: Vec<String> = vec![];
    let head = rows.iter().any(J::is_object) as u32;
    for (r, row) in (head..MAX_ROWS).zip(&rows) {
        let mut put = |c: usize, v: &J| {
            if c < MAX_COLS as usize && let Some(v) = value(v) {
                s.set_content(Pos::new(r, c as u32), Content::Value(v));
            }
        };
        match row {
            J::Object(o) => {
                for (k, v) in o {
                    let c = names.iter().position(|n| n == k).unwrap_or_else(|| {
                        names.push(k.clone());
                        names.len() - 1
                    });
                    put(c, v);
                }
            }
            J::Array(a) => a.iter().enumerate().for_each(|(c, v)| put(c, v)),
            v => put(0, v),
        }
    }
    for (c, n) in names.iter().take(MAX_COLS as usize).enumerate() {
        s.set_content(Pos::new(0, c as u32), Content::Value(Value::text(n)));
        s.set_style(Pos::new(0, c as u32), Arc::new(Style { bold: true, ..Default::default() }));
    }
    Ok(wb)
}

/// Writes to a temporary file first, so a failure never damages the old file.
pub fn save(path: &Path, wb: &Workbook, eng: &Engine, active: SheetId, csv: u8) -> Result<(), String> {
    write_atomic(path, &encode(path, wb, eng, active, csv)?)
}

/// What can stand between the values in a `.csv` file.
pub const SEPARATORS: [(u8, &str); 4] = [(b',', "Comma"), (b';', "Semicolon"), (b'|', "Vertical bar"), (b'\t', "Tab")];

/// The content of a file. The name decides the format; `csv` stands between the values of a `.csv` file.
pub fn encode(path: &Path, wb: &Workbook, eng: &Engine, active: SheetId, csv: u8) -> Result<Vec<u8>, String> {
    Ok(match extension(path).as_str() {
        "xlsx" => xlsx_write::write(wb, eng, active)?,
        EXT | "hexa" => to_json(wb)?,
        "csv" => to_csv(wb, eng, active, csv)?,
        "tsv" | "tab" | "txt" => to_csv(wb, eng, active, b'\t')?,
        "html" | "htm" => to_html(wb, eng, active, false).into_bytes(),
        e => return Err(format!("Cannot save files of type \".{e}\".")),
    })
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    let run = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    run().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                "Windows refused to write this file. It may be open in another program or read-only.".to_string()
            }
            _ => format!("Cannot write the file: {e}"),
        }
    })
}

/// UTF-8 with or without BOM, UTF-16, or Windows-1252 as a fallback.
pub fn decode(b: &[u8]) -> String {
    let wide = |b: &[u8], f: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&b.chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>())
    };
    match b {
        [0xEF, 0xBB, 0xBF, r @ ..] => String::from_utf8_lossy(r).into_owned(),
        [0xFF, 0xFE, r @ ..] => wide(r, u16::from_le_bytes),
        [0xFE, 0xFF, r @ ..] => wide(r, u16::from_be_bytes),
        _ => match std::str::from_utf8(b) {
            Ok(s) => s.to_string(),
            Err(_) => {
                const HIGH: [char; 32] = [
                    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
                    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
                ];
                b.iter().map(|c| if (0x80..0xA0).contains(c) { HIGH[*c as usize - 0x80] } else { *c as char }).collect()
            }
        },
    }
}

fn sniff_delimiter(t: &str) -> u8 {
    let mut best = (b',', 0);
    for d in [b',', b';', b'\t', b'|'] {
        // Delimiters per record; line breaks inside quotes do not end a record.
        let (mut counts, mut quoted, mut blank) = (vec![0usize], false, true);
        for b in t.bytes().take(100_000) {
            quoted ^= b == b'"';
            if b == b'\n' && !quoted {
                if counts.len() == 10 {
                    break;
                }
                if !blank {
                    counts.push(0);
                }
                blank = true;
            } else if b != b'\r' {
                blank = false;
                *counts.last_mut().unwrap() += (b == d && !quoted) as usize;
            }
        }
        if blank && counts.len() > 1 {
            counts.pop();
        }
        let min = counts.iter().copied().min().unwrap_or(0);
        if min > best.1 {
            best = (d, min);
        }
    }
    best.0
}

pub fn from_csv(text: &str, tsv: bool, name: &str) -> Workbook {
    let mut wb = Workbook::default();
    let nm: String = name.chars().filter(|c| !"[]:*?/\\'".contains(*c)).take(31).collect();
    if !nm.trim().is_empty() {
        wb.sheets[0].name = nm;
    }
    let mut rd = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(if tsv { b'\t' } else { sniff_delimiter(text) })
        .from_reader(text.as_bytes());
    let s = &mut wb.sheets[0];
    for rec in rd.records().map_while(Result::ok) {
        // The reader skips blank lines, so take the row from the line position.
        let row = s.used().map_or(0, |u| u.row + 1).max(rec.position().map_or(0, |p| p.record()) as u32);
        if row >= MAX_ROWS {
            break;
        }
        for (c, t) in rec.iter().take(MAX_COLS as usize).enumerate() {
            if t.is_empty() {
                continue;
            }
            let p = Pos::new(row, c as u32);
            // Codes such as 00123 or 16-digit card numbers would lose digits.
            let digits = t.bytes().all(|b| b.is_ascii_digit());
            if digits && (t.len() > 1 && t.starts_with('0') || t.len() > 15) {
                s.set_content(p, Content::Value(Value::text(t)));
            } else {
                ops::enter_lenient(s, p, t);
            }
        }
    }
    wb
}

fn to_csv(wb: &Workbook, eng: &Engine, id: SheetId, delim: u8) -> Result<Vec<u8>, String> {
    let s = wb.sheet(id).ok_or("The sheet no longer exists.")?;
    // The BOM makes Excel read the file as UTF-8.
    let mut out = vec![0xEF, 0xBB, 0xBF];
    let mut w = csv::WriterBuilder::new().delimiter(delim).terminator(csv::Terminator::CRLF).from_writer(&mut out);
    if let Some(r) = extent(s, eng) {
        for row in 0..=r.row {
            let rec = (0..=r.col).map(|c| {
                let p = Pos::new(row, c);
                let v = eng.value_in(wb, s, p);
                let fmt = &s.style(p).fmt;
                // General numbers keep full precision.
                if fmt == "General" { v.plain() } else { numfmt::format(&v, fmt).text }
            });
            w.write_record(rec).map_err(|e| e.to_string())?;
        }
    }
    w.flush().map_err(|e| e.to_string())?;
    drop(w);
    Ok(out)
}

/// Last row and column with content, spilled values included.
pub fn extent(s: &Sheet, eng: &Engine) -> Option<Pos> {
    let mut e: Option<Pos> = None;
    let mut add = |p: Pos| {
        e = Some(e.map_or(p, |x: Pos| Pos::new(x.row.max(p.row), x.col.max(p.col))));
    };
    for (p, c) in s.cells.iter() {
        if c.content != Content::Empty {
            add(eng.spill_range(s.id, *p).map_or(*p, |r| r.end));
        }
    }
    e
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Rough width of a number in pixels, for text of the given size in points.
fn number_width(t: &str, pt: f32) -> f32 {
    let em = pt * 4.0 / 3.0;
    let part = |c| match c {
        '.' | ',' | ' ' | ':' => 0.25,
        '-' | '/' | '(' | ')' => 0.4,
        _ => 0.55,
    };
    t.chars().map(|c| part(c) * em).sum()
}

pub fn to_html(wb: &Workbook, eng: &Engine, id: SheetId, print: bool) -> String {
    let Some(s) = wb.sheet(id) else { return String::new() };
    let hex = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let mut h = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>\
         body{{font:11pt 'Segoe UI',sans-serif;margin:16px}}table{{border-collapse:collapse;table-layout:fixed}}\
         td{{padding:0 4px;line-height:1.25;overflow:hidden;white-space:nowrap;vertical-align:middle{}}}\
         *{{print-color-adjust:exact;-webkit-print-color-adjust:exact}}</style></head><body>",
        esc(&s.name),
        if s.gridlines { ";border:1px solid #d5d8dc" } else { "" }
    );
    let rules = cond::prepare(wb, eng, s);
    h.push_str("<div style=\"position:relative\">");
    if let Some(e) = extent(s, eng) {
        let cols: Vec<u32> = (0..=e.col).filter(|c| s.col_width(*c) > 0.0).collect();
        let total: f32 = cols.iter().map(|c| s.col_width(*c)).sum();
        h.push_str(&format!("<table style=\"width:{total}px\"><colgroup>"));
        for c in &cols {
            h.push_str(&format!("<col style=\"width:{}px\">", s.col_width(*c)));
        }
        h.push_str("</colgroup>");
        for row in (0..=e.row).filter(|r| s.row_height(*r) > 0.0) {
            h.push_str(&format!("<tr style=\"height:{}px\">", s.row_height(row)));
            for c in &cols {
                let p = Pos::new(row, *c);
                let mut span = String::new();
                if let Some(m) = s.merge_at(p) {
                    if m.start != p {
                        continue;
                    }
                    span = format!(" colspan=\"{}\" rowspan=\"{}\"", (m.start.col..=m.end.col.min(e.col)).filter(|c| s.col_width(*c) > 0.0).count(), (m.start.row..=m.end.row.min(e.row)).filter(|r| s.row_height(*r) > 0.0).count());
                }
                let v = eng.value_in(wb, s, p);
                let st = s.style(p);
                let mut sh = numfmt::format(&v, &st.fmt);
                let look = cond::look(&rules, wb, eng, id, p, &v);
                let room = s.col_width(*c) - 8.0;
                let wide = |t: &str| number_width(t, st.size as f32 / 10.0) > room + 2.0;
                if let Value::Num(n) = v
                    && span.is_empty()
                    && wide(&sh.text)
                {
                    // A cut number would read as a different number.
                    let sign = if n < 0.0 { "-" } else { "" };
                    let general = st.fmt.eq_ignore_ascii_case("general");
                    let short = (0..9).rev().map(|d| format!("{sign}{}", numfmt::fixed(n, d))).find(|t| general && !wide(t));
                    sh.text = short.unwrap_or_else(|| "#".repeat(((room / 9.0) as usize).max(1)));
                }
                // Text runs over empty neighbours, as on the screen.
                let mut over = None;
                if matches!(v, Value::Text(_)) && !st.wrap && span.is_empty() && matches!(st.h, HAlign::Auto | HAlign::Left) {
                    let free = |q: Pos| eng.value_in(wb, s, q).is_empty() && s.merge_at(q).is_none();
                    let n = (*c + 1..=e.col).take_while(|k| free(Pos::new(row, *k))).count() as u32;
                    if n > 0 || *c == e.col {
                        let w: f32 = (*c..=*c + n).map(|k| s.col_width(k)).sum();
                        over = Some(if *c + n == e.col { "auto".to_string() } else { format!("{}px", w - 8.0) });
                    }
                }
                let mut css = String::new();
                let align = match st.h {
                    HAlign::Left => "left",
                    HAlign::Center => "center",
                    HAlign::Right => "right",
                    HAlign::Auto => match v {
                        Value::Num(_) => "right",
                        Value::Bool(_) | Value::Err(_) => "center",
                        _ => "left",
                    },
                };
                css.push_str(&format!("text-align:{align};"));
                for (on, t) in [
                    (st.bold || look.bold, "font-weight:600;"),
                    (st.italic, "font-style:italic;"),
                    (st.underline, "text-decoration:underline;"),
                    (st.strike, "text-decoration:line-through;"),
                    (st.wrap, "white-space:pre-wrap;"),
                    (st.v == VAlign::Top, "vertical-align:top;"),
                    (st.v == VAlign::Bottom, "vertical-align:bottom;"),
                ] {
                    if on {
                        css.push_str(t);
                    }
                }
                if st.size != 110 {
                    css.push_str(&format!("font-size:{}pt;", st.size as f32 / 10.0));
                }
                if let Some(c) = look.color.or(sh.color).or(st.color) {
                    css.push_str(&format!("color:{};", hex(c)));
                }
                if let Some(c) = look.fill.or(st.fill) {
                    css.push_str(&format!("background-color:{};", hex(c)));
                }
                if let Some((t, c)) = look.bar {
                    let c = hex(c.map(|x| 255 - ((255 - x) as f32 * 0.4) as u8));
                    css.push_str(&format!("background-image:linear-gradient({c},{c});background-size:{}% 100%;background-repeat:no-repeat;", t * 100.0));
                }
                for (b, side) in st.borders.iter().zip(["top", "right", "bottom", "left"]) {
                    if let Some(b) = b {
                        let w = if b.thick { 2 } else { 1 };
                        css.push_str(&format!("border-{side}:{w}px solid {};", hex(b.color)));
                    }
                }
                let text = esc(&sh.text);
                match over {
                    Some(w) => h.push_str(&format!("<td style=\"{css}overflow:visible\"><div style=\"width:{w};overflow:{}\">{text}</div></td>", if w == "auto" { "visible" } else { "hidden" })),
                    None => h.push_str(&format!("<td{span} style=\"{css}\">{text}</td>")),
                }
            }
            h.push_str("</tr>");
        }
        h.push_str("</table>");
    }
    for c in &s.charts {
        h.push_str(&format!("<div style=\"position:absolute;left:{}px;top:{}px\">{}</div>", c.x, c.y, crate::ui::charts::svg(wb, eng, c)));
    }
    // Room for the charts, so that they get their own pages if needed.
    let (w, y) = s.charts.iter().fold((0.0, 0.0), |a: (f64, f64), c| (a.0.max(c.x + c.w as f64), a.1.max(c.y + c.h as f64)));
    h.push_str(&format!("<div style=\"position:absolute;top:0;left:0;z-index:-1;width:{w}px;height:{y}px\"></div></div>"));
    if print {
        h.push_str("<script>addEventListener('load',()=>print())</script>");
    }
    h.push_str("</body></html>");
    h
}

// Native format ------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct FileDoc {
    format: String,
    version: u32,
    styles: Vec<Style>,
    sheets: Vec<SheetDoc>,
    #[serde(default)]
    names: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct CellDoc {
    r: u32,
    c: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    t: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    b: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    e: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    f: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    s: Option<usize>,
}

#[derive(Serialize, Deserialize)]
struct SheetDoc {
    id: SheetId,
    name: String,
    cells: Vec<CellDoc>,
    col_w: Vec<(u32, f32)>,
    row_h: Vec<(u32, f32)>,
    col_style: Vec<(u32, usize)>,
    row_style: Vec<(u32, usize)>,
    hidden_rows: Vec<u32>,
    hidden_cols: Vec<u32>,
    filtered_rows: Vec<u32>,
    filter: Option<Filter>,
    merges: Vec<Range>,
    freeze: (u32, u32),
    notes: Vec<(Pos, String)>,
    charts: Vec<Chart>,
    cond: Vec<CondFmt>,
    validations: Vec<Validation>,
    gridlines: bool,
    tab_color: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<crate::ops::Summary>,
}

pub fn to_json(wb: &Workbook) -> Result<Vec<u8>, String> {
    let mut styles: Vec<Style> = vec![];
    let mut index: HashMap<Arc<Style>, usize> = HashMap::new();
    let mut ix = |s: &Arc<Style>| {
        *index.entry(s.clone()).or_insert_with(|| {
            styles.push((**s).clone());
            styles.len() - 1
        })
    };
    let mut sheets = vec![];
    for s in &wb.sheets {
        let mut cells = vec![];
        for (p, c) in s.cells.iter() {
            let mut d = CellDoc { r: p.row, c: p.col, n: None, t: None, b: None, e: None, f: None, s: c.style.as_ref().map(&mut ix) };
            let v = match &c.content {
                Content::Empty => None,
                Content::Value(v) => Some(v),
                Content::Formula(f) => {
                    d.f = Some(f.text.clone());
                    f.cached.as_ref()
                }
            };
            match v {
                Some(Value::Num(n)) => d.n = Some(*n),
                Some(Value::Text(t)) => d.t = Some(t.to_string()),
                Some(Value::Bool(b)) => d.b = Some(*b),
                Some(Value::Err(e)) => d.e = Some(e.text().into()),
                _ => {}
            }
            cells.push(d);
        }
        sheets.push(SheetDoc {
            id: s.id,
            name: s.name.clone(),
            cells,
            col_w: s.col_w.iter().map(|(k, v)| (*k, *v)).collect(),
            row_h: s.row_h.iter().map(|(k, v)| (*k, *v)).collect(),
            col_style: s.col_style.iter().map(|(k, v)| (*k, ix(v))).collect(),
            row_style: s.row_style.iter().map(|(k, v)| (*k, ix(v))).collect(),
            hidden_rows: s.hidden_rows.iter().copied().collect(),
            hidden_cols: s.hidden_cols.iter().copied().collect(),
            filtered_rows: s.filtered_rows.iter().copied().collect(),
            filter: s.filter.clone(),
            merges: s.merges.clone(),
            freeze: s.freeze,
            notes: s.notes.iter().map(|(p, n)| (*p, n.to_string())).collect(),
            charts: s.charts.clone(),
            cond: s.cond.clone(),
            validations: s.validations.clone(),
            gridlines: s.gridlines,
            tab_color: s.tab_color,
            summary: s.summary.as_deref().cloned(),
        });
    }
    let doc = FileDoc {
        format: "hexagrid".into(),
        version: 1,
        styles,
        sheets,
        names: wb.names.iter().map(|(k, v)| (k.clone(), v.text.clone())).collect(),
    };
    serde_json::to_vec(&doc).map_err(|e| e.to_string())
}

pub fn from_json(b: &[u8]) -> Result<Workbook, String> {
    let d: FileDoc = serde_json::from_slice(b).map_err(|e| format!("This is not a valid HexaGrid file: {e}"))?;
    if d.format != "hexagrid" {
        return Err("This is not a HexaGrid file.".into());
    }
    if d.version > 1 {
        return Err("This file was made with a newer version of HexaGrid.".into());
    }
    let styles: Vec<Arc<Style>> = d.styles.into_iter().map(Arc::new).collect();
    let st = |i: usize| styles.get(i).cloned().unwrap_or(default_style().clone());
    let in_sheet = |p: Pos| p.row < MAX_ROWS && p.col < MAX_COLS;
    let mut wb = Workbook { sheets: vec![], names: BTreeMap::new(), next_id: 1 };
    for x in d.sheets {
        let mut s = Sheet::new(x.id, x.name);
        for c in x.cells {
            let p = Pos::new(c.r, c.c);
            if !in_sheet(p) {
                continue;
            }
            let v = match (c.n, c.t, c.b, c.e) {
                (Some(n), ..) => Some(Value::Num(n)),
                (_, Some(t), ..) => Some(Value::text(t)),
                (_, _, Some(b), _) => Some(Value::Bool(b)),
                (.., Some(e)) => ErrKind::parse(&e).map(Value::Err),
                _ => None,
            };
            let content = match (c.f, v) {
                (Some(f), v) => Content::Formula(Arc::new(restore(&f, v))),
                (None, Some(v)) => Content::Value(v),
                _ => Content::Empty,
            };
            s.cells.insert(p, Cell { content, style: c.s.map(st) });
        }
        s.col_w = x.col_w.into_iter().collect();
        s.row_h = x.row_h.into_iter().collect();
        s.col_style = x.col_style.into_iter().map(|(k, i)| (k, st(i))).collect();
        s.row_style = x.row_style.into_iter().map(|(k, i)| (k, st(i))).collect();
        s.hidden_rows = x.hidden_rows.into_iter().collect();
        s.hidden_cols = x.hidden_cols.into_iter().collect();
        s.filtered_rows = x.filtered_rows.into_iter().collect();
        s.filter = x.filter;
        s.merges = x.merges;
        s.freeze = x.freeze;
        s.notes = x.notes.into_iter().map(|(p, n)| (p, Arc::from(n))).collect();
        s.charts = x.charts;
        s.cond = x.cond;
        s.validations = x.validations;
        s.gridlines = x.gridlines;
        s.tab_color = x.tab_color;
        s.summary = x.summary.filter(|o| o.valid()).map(Arc::new);
        wb.next_id = wb.next_id.max(s.id + 1);
        wb.sheets.push(s);
    }
    for (k, v) in d.names {
        if let Ok(f) = Formula::arc(&v) {
            wb.names.insert(k, f);
        }
    }
    Ok(wb)
}

/// A formula from a file. An unsupported one keeps its text and stored result.
pub fn restore(text: &str, stored: Option<Value>) -> Formula {
    match Formula::new(text) {
        Ok(mut f) => {
            if !supported(&f.ast) {
                f.cached = Some(stored.unwrap_or(Value::Err(ErrKind::Name)));
            }
            f
        }
        Err(_) => Formula {
            text: text.to_string(),
            ast: crate::formula::Expr::Lit(Value::Err(ErrKind::Name)),
            cached: Some(stored.unwrap_or(Value::Err(ErrKind::Name))),
        },
    }
}

fn supported(e: &crate::formula::Expr) -> bool {
    use crate::formula::Expr::*;
    match e {
        Call(n, a) => crate::functions::info(n).is_some() && a.iter().all(supported),
        Neg(a) | Pos(a) | Pct(a) => supported(a),
        Bin(_, a, b) => supported(a) && supported(b),
        _ => true,
    }
}
