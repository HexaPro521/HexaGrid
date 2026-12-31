//! Reader for Office Open XML workbooks.

use crate::formula::{Formula, parse_full_ref, parse_ref};
use crate::io::{Loaded, restore};
use crate::model::*;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read};
use std::sync::Arc;

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// Largest part of a file, unpacked. Opening one takes about eight times as much
/// memory, and a 32-bit program (the web version too) can use 2 to 4 GB in all.
const MAX_PART: u64 = if cfg!(target_pointer_width = "32") { 1 << 27 } else { 1 << 30 };

fn part(z: &mut Zip, name: &str) -> Option<String> {
    let mut f = z.by_name(name.trim_start_matches('/')).ok()?;
    // Guards against archives that expand without limit.
    let mut b = vec![];
    f.by_ref().take(MAX_PART).read_to_end(&mut b).ok()?;
    Some(crate::io::decode(&b))
}

fn doc(t: &str) -> Result<Document<'_>, String> {
    let opt = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: u32::MAX, ..Default::default() };
    Document::parse_with_options(t, opt).map_err(|e| format!("The file is damaged: {e}"))
}

fn kids<'a, 'i: 'a>(n: Node<'a, 'i>, tag: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.tag_name().name() == tag)
}

fn kid<'a, 'i: 'a>(n: Node<'a, 'i>, tag: &'static str) -> Option<Node<'a, 'i>> {
    kids(n, tag).next()
}

fn deep<'a, 'i: 'a>(n: Node<'a, 'i>, tag: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.descendants().filter(move |c| c.tag_name().name() == tag)
}

fn attr<T: std::str::FromStr>(n: Node, a: &str) -> Option<T> {
    n.attribute(a)?.parse().ok()
}

fn flag(n: Node, a: &str) -> bool {
    matches!(n.attribute(a), Some("1" | "true"))
}

/// `<b/>` and `<b val="1"/>` are on, `<b val="0"/>` is off.
fn on(n: Node, tag: &'static str) -> bool {
    kid(n, tag).is_some_and(|b| !matches!(b.attribute("val"), Some("0" | "false" | "none")))
}

fn rel_id<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value())
}

/// Relationship id → (type, resolved target).
fn rels(z: &mut Zip, of: &str) -> HashMap<String, (String, String)> {
    let (dir, file) = of.rsplit_once('/').unwrap_or(("", of));
    let path = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let Some(t) = part(z, &path) else { return HashMap::new() };
    let Ok(d) = doc(&t) else { return HashMap::new() };
    kids(d.root_element(), "Relationship")
        .filter_map(|r| {
            let target = r.attribute("Target")?;
            let full = if let Some(t) = target.strip_prefix('/') {
                t.to_string()
            } else {
                let mut p: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
                for s in target.split('/') {
                    match s {
                        ".." => {
                            p.pop();
                        }
                        "." => {}
                        s => p.push(s),
                    }
                }
                p.join("/")
            };
            let kind = r.attribute("Type")?.rsplit('/').next()?.to_string();
            Some((r.attribute("Id")?.to_string(), (kind, full)))
        })
        .collect()
}

/// Undoes `_x000D_` style escapes.
fn unescape(t: &str) -> String {
    if !t.contains("_x") {
        return t.to_string();
    }
    let mut out = String::new();
    let mut i = 0;
    while i < t.len() {
        let r = &t[i..];
        if r.starts_with("_x")
            && r.as_bytes().get(6) == Some(&b'_')
            && let Some(c) = r.get(2..6).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32)
        {
            if c != '\r' {
                out.push(c);
            }
            i += 7;
        } else {
            let c = r.chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Text of a shared or inline string, without phonetic hints.
fn rich(n: Node) -> String {
    let t: String = n
        .descendants()
        .filter(|t| t.tag_name().name() == "t" && !t.ancestors().any(|a| a.tag_name().name() == "rPh"))
        .filter_map(|t| t.text())
        .collect();
    unescape(&t)
}

struct Colors(Vec<Rgb>);

fn hex(s: &str) -> Option<Rgb> {
    let s = if s.len() == 8 { s.get(2..)? } else { s };
    let n = u32::from_str_radix(s, 16).ok().filter(|_| s.len() == 6)?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// Colours 8 to 63 of the legacy palette.
const INDEXED: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080,
    0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080,
    0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF,
    0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00,
    0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399,
    0x333333,
];

impl Colors {
    fn load(theme: Option<String>) -> Colors {
        let mut v: Vec<Rgb> = vec![];
        if let Some(t) = theme
            && let Ok(d) = doc(&t)
            && let Some(s) = deep(d.root(), "clrScheme").next()
        {
            for tag in ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6"] {
                let c = kid(s, tag)
                    .and_then(|c| c.first_element_child())
                    .and_then(|c| c.attribute("lastClr").or(c.attribute("val")))
                    .and_then(hex);
                v.push(c.unwrap_or([0, 0, 0]));
            }
        }
        if v.is_empty() {
            v = [0xFFFFFFu32, 0, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47]
                .map(|n| [(n >> 16) as u8, (n >> 8) as u8, n as u8])
                .to_vec();
        }
        Colors(v)
    }

    fn get(&self, n: Option<Node>) -> Option<Rgb> {
        let n = n?;
        let base = if let Some(c) = n.attribute("rgb") {
            hex(c)?
        } else if let Some(t) = attr::<usize>(n, "theme") {
            *self.0.get(t)?
        } else {
            let i = attr::<usize>(n, "indexed")?;
            let c = *INDEXED.get(if i < 8 { i } else { i - 8 })?;
            [(c >> 16) as u8, (c >> 8) as u8, c as u8]
        };
        let tint: f64 = attr(n, "tint").unwrap_or(0.0);
        // Tint in RGB is close to the HLS definition and keeps greys exact.
        Some(base.map(|c| {
            let c = c as f64;
            (if tint < 0.0 { c * (1.0 + tint) } else { c + (255.0 - c) * tint }).round().clamp(0.0, 255.0) as u8
        }))
    }
}

fn builtin(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 6 => "$#,##0;-$#,##0",
        7 | 8 => "$#,##0.00;-$#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 | 38 => "#,##0;(#,##0)",
        39 | 40 => "#,##0.00;(#,##0.00)",
        41 => "_(* #,##0_);_(* (#,##0);_(* \"-\"_);_(@_)",
        42 => "_($* #,##0_);_($* (#,##0);_($* \"-\"_);_(@_)",
        43 => "_(* #,##0.00_);_(* (#,##0.00);_(* \"-\"??_);_(@_)",
        44 => "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "0.0E+0",
        49 => "@",
        _ => "General",
    }
}

#[derive(Clone, Default)]
struct Dxf {
    fill: Option<Rgb>,
    color: Option<Rgb>,
    bold: bool,
}

struct Styles {
    xfs: Vec<Arc<Style>>,
    dxfs: Vec<Dxf>,
}

fn styles(t: Option<String>, col: &Colors) -> Result<Styles, String> {
    let Some(t) = t else { return Ok(Styles { xfs: vec![], dxfs: vec![] }) };
    let d = doc(&t)?;
    let root = d.root_element();
    let list = |tag: &'static str, item: &'static str| -> Vec<Node> {
        kid(root, tag).map(|n| kids(n, item).collect()).unwrap_or_default()
    };
    let fmts: HashMap<u32, String> = list("numFmts", "numFmt")
        .into_iter()
        .filter_map(|n| Some((attr(n, "numFmtId")?, n.attribute("formatCode")?.to_string())))
        .collect();
    let fonts = list("fonts", "font");
    let fills = list("fills", "fill");
    let borders = list("borders", "border");
    let fill_of = |f: Node, dxf: bool| {
        let p = kid(f, "patternFill")?;
        match p.attribute("patternType") {
            Some("none") => None,
            None if !dxf => None,
            _ if dxf => col.get(kid(p, "bgColor")).or(col.get(kid(p, "fgColor"))),
            Some("solid") => col.get(kid(p, "fgColor")),
            _ => col.get(kid(p, "bgColor")).or(col.get(kid(p, "fgColor"))),
        }
    };
    let mut xfs = vec![];
    for x in list("cellXfs", "xf") {
        let mut s = Style::default();
        if let Some(f) = attr::<usize>(x, "fontId").and_then(|i| fonts.get(i)) {
            s.bold = on(*f, "b");
            s.italic = on(*f, "i");
            s.underline = on(*f, "u");
            s.strike = on(*f, "strike");
            if let Some(z) = kid(*f, "sz").and_then(|n| attr::<f32>(n, "val")) {
                s.size = (z.clamp(1.0, 409.0) * 10.0).round() as u16;
            }
            // Black is the automatic colour, so it adapts to the dark theme.
            s.color = col.get(kid(*f, "color")).filter(|c| *c != [0, 0, 0]);
        }
        s.fill = attr::<usize>(x, "fillId").and_then(|i| fills.get(i)).and_then(|f| fill_of(*f, false));
        if let Some(b) = attr::<usize>(x, "borderId").and_then(|i| borders.get(i)) {
            for (i, tag) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
                s.borders[i] = kid(*b, tag).and_then(|e| {
                    let st = e.attribute("style").filter(|s| *s != "none")?;
                    let thick = matches!(st, "medium" | "thick" | "double" | "mediumDashed");
                    Some(Border { thick, color: col.get(kid(e, "color")).unwrap_or([0, 0, 0]) })
                });
            }
        }
        if let Some(id) = attr::<u32>(x, "numFmtId") {
            s.fmt = fmts.get(&id).cloned().unwrap_or_else(|| builtin(id).to_string());
        }
        s.v = VAlign::Bottom;
        if let Some(a) = kid(x, "alignment") {
            s.h = match a.attribute("horizontal") {
                Some("left") => HAlign::Left,
                Some("center" | "centerContinuous") => HAlign::Center,
                Some("right") => HAlign::Right,
                _ => HAlign::Auto,
            };
            s.v = match a.attribute("vertical") {
                Some("top") => VAlign::Top,
                Some("center") => VAlign::Middle,
                _ => VAlign::Bottom,
            };
            s.wrap = flag(a, "wrapText");
        }
        xfs.push(Arc::new(s));
    }
    let dxfs = list("dxfs", "dxf")
        .into_iter()
        .map(|x| Dxf {
            fill: kid(x, "fill").and_then(|f| fill_of(f, true)),
            color: kid(x, "font").and_then(|f| col.get(kid(f, "color"))),
            bold: kid(x, "font").is_some_and(|f| on(f, "b")),
        })
        .collect();
    Ok(Styles { xfs, dxfs })
}

/// Removes the prefixes that newer functions have inside files.
fn clean_formula(t: &str) -> String {
    let mut t = t.replace("_xlfn.", "").replace("_xlws.", "").replace("_xlpm.", "");
    while let Some(i) = t.find("ANCHORARRAY(") {
        let Some(e) = t[i..].find(')') else { break };
        t = format!("{}{}#{}", &t[..i], &t[i + 12..i + e], &t[i + e + 1..]);
    }
    t
}

fn range(s: &str) -> Option<Range> {
    parse_ref(s.trim()).map(|r| r.range())
}

pub fn read(bytes: &[u8]) -> Result<Loaded, String> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| "This is not a valid .xlsx file. It may be damaged or protected by a password.".to_string())?;
    for i in 0..z.len() {
        if z.by_index_raw(i).is_ok_and(|f| f.name().is_ok_and(|n| n.ends_with(".xml")) && f.size() > MAX_PART) {
            return Err(if cfg!(target_pointer_width = "32") {
                "This file is too large for the 32-bit and web versions of HexaGrid. Open it with the 64-bit version."
            } else {
                "This file is too large."
            }
            .into());
        }
    }
    let mut warn: BTreeSet<&'static str> = BTreeSet::new();
    let root = rels(&mut z, "");
    let main = root
        .values()
        .find(|r| r.0 == "officeDocument")
        .map_or("xl/workbook.xml".to_string(), |r| r.1.clone());
    let wrels = rels(&mut z, &main);
    let find = |k: &str| wrels.values().find(|r| r.0 == k).map(|r| r.1.clone());
    if find("vbaProject").is_some() {
        warn.insert("Macros");
    }
    let theme = find("theme").and_then(|p| part(&mut z, &p));
    let col = Colors::load(theme);
    let sty = styles(find("styles").and_then(|p| part(&mut z, &p)), &col)?;
    let shared: Vec<Arc<str>> = match find("sharedStrings").and_then(|p| part(&mut z, &p)) {
        Some(t) => kids(doc(&t)?.root_element(), "si").map(|n| Arc::from(rich(n))).collect(),
        None => vec![],
    };
    let wt = part(&mut z, &main).ok_or("The file has no workbook.")?;
    let wd = doc(&wt)?;
    let mut wb = Workbook { sheets: vec![], names: BTreeMap::new(), next_id: 1 };
    let mut paths = vec![];
    for s in deep(wd.root(), "sheet") {
        let name = s.attribute("name").unwrap_or("Sheet");
        let Some((kind, path)) = rel_id(s).and_then(|id| wrels.get(id)) else { continue };
        if kind != "worksheet" {
            warn.insert("Chart sheets and macro sheets");
            continue;
        }
        if s.attribute("state").is_some_and(|x| x != "visible") {
            warn.insert("Hidden state of sheets (they are shown here)");
        }
        let id = wb.next_id;
        wb.next_id += 1;
        wb.sheets.push(Sheet::new(id, name));
        paths.push(path.clone());
    }
    let date1904 = deep(wd.root(), "workbookPr").next().is_some_and(|p| flag(p, "date1904"));
    let ids: HashMap<String, SheetId> = wb.sheets.iter().map(|s| (s.name.to_lowercase(), s.id)).collect();
    for n in deep(wd.root(), "definedName") {
        let (Some(name), Some(t)) = (n.attribute("name"), n.text()) else { continue };
        if name.starts_with("_xlnm") || flag(n, "hidden") {
            continue;
        }
        match Formula::arc(&clean_formula(t)) {
            Ok(f) => {
                wb.names.entry(name.to_uppercase()).or_insert(f);
            }
            Err(_) => {
                warn.insert("Some defined names");
            }
        }
    }
    for (i, path) in paths.iter().enumerate() {
        let t = part(&mut z, path).ok_or("The file is damaged: a sheet is missing.")?;
        let d = doc(&t)?;
        let s = &mut wb.sheets[i];
        sheet(s, d.root_element(), &shared, &sty, &col, &mut warn, date1904);
        for g in deep(d.root(), "sparklineGroup") {
            let kind = match g.attribute("type") {
                Some("column") => ",\"column\"",
                Some("stacked") => ",\"winloss\"",
                _ => "",
            };
            for k in deep(g, "sparkline") {
                let at = kid(k, "sqref").and_then(|n| n.text()).and_then(range);
                let (Some(at), Some(t)) = (at, kid(k, "f").and_then(|n| n.text())) else { continue };
                // The own sheet need not be named.
                let own = [format!("{}!", s.name), format!("'{}'!", s.name.replace('\'', "''"))];
                let t = own.iter().find_map(|o| t.strip_prefix(o.as_str())).unwrap_or(t);
                let free = s.cells.get(&at.start).is_none_or(|c| matches!(c.content, Content::Empty));
                match Formula::arc(&format!("SPARKLINE({t}{kind})")) {
                    Ok(f) if free => s.set_content(at.start, Content::Formula(f)),
                    _ => drop(warn.insert("Some tiny charts in cells")),
                }
            }
        }
        for (kind, target) in rels(&mut z, path).into_values() {
            match kind.as_str() {
                "comments" => {
                    if let Some(t) = part(&mut z, &target) {
                        for c in deep(doc(&t)?.root(), "comment") {
                            if let Some(r) = c.attribute("ref").and_then(range) {
                                s.notes.insert(r.start, Arc::from(rich(c).trim()));
                            }
                        }
                    }
                }
                "threadedComment" => {
                    warn.insert("Comment threads (kept as notes)");
                }
                "drawing" => {
                    let dr = rels(&mut z, &target);
                    if let Some(t) = part(&mut z, &target) {
                        drawing(s, &mut z, &t, &dr, &ids, &mut warn)?;
                    }
                }
                "pivotTable" => {
                    warn.insert("Pivot tables (kept as values)");
                }
                "table" => {
                    warn.insert("Table objects (kept as normal cells)");
                }
                _ => {}
            }
        }
    }
    Ok(Loaded { wb, warnings: warn.into_iter().map(String::from).collect(), separator: None })
}

fn sheet(
    s: &mut Sheet,
    root: Node,
    shared: &[Arc<str>],
    sty: &Styles,
    col: &Colors,
    warn: &mut BTreeSet<&'static str>,
    date1904: bool,
) {
    let plain = sty.xfs.first().cloned();
    let style = |i: usize| -> Option<Arc<Style>> {
        let x = sty.xfs.get(i)?;
        // The first style is the workbook default.
        (i != 0 || plain.as_ref().is_some_and(|p| p.fill.is_some() || p.bold)).then(|| x.clone())
    };
    s.tab_color = kid(root, "sheetPr").and_then(|p| col.get(kid(p, "tabColor")));
    if let Some(v) = kid(root, "sheetViews").and_then(|v| kid(v, "sheetView")) {
        s.gridlines = v.attribute("showGridLines").is_none_or(|a| a != "0" && a != "false");
        if let Some(p) = kid(v, "pane")
            && p.attribute("state").is_some_and(|x| x.starts_with("frozen"))
        {
            let n = |a| attr::<f64>(p, a).unwrap_or(0.0).clamp(0.0, 1000.0) as u32;
            s.freeze = (n("ySplit"), n("xSplit"));
        }
    }
    // Files leave out columns of standard width, which is 64 pixels in Excel.
    let std = kid(root, "sheetFormatPr").and_then(|f| attr::<f32>(f, "defaultColWidth")).filter(|w| *w > 0.0);
    let std = std.map_or(64.0, |w| (w * 7.0).round().clamp(4.0, 2000.0));
    for c in 0..STD_COLS {
        s.col_w.insert(c, std);
    }
    for c in kid(root, "cols").into_iter().flat_map(|n| kids(n, "col")) {
        let (Some(a), Some(b)) = (attr::<u32>(c, "min"), attr::<u32>(c, "max")) else { continue };
        let (a, b) = (a.max(1) - 1, b.min(MAX_COLS).max(1) - 1);
        let st = attr::<usize>(c, "style").and_then(style);
        for i in a..=b {
            if let Some(w) = attr::<f32>(c, "width")
                && i < a + 512
            {
                s.col_w.insert(i, (w * 7.0).round().clamp(4.0, 2000.0));
            }
            if flag(c, "hidden") {
                s.hidden_cols.insert(i);
            }
            if let Some(st) = &st {
                s.col_style.insert(i, st.clone());
            }
        }
    }
    let mut master: HashMap<u32, (Pos, Arc<Formula>)> = HashMap::new();
    let mut arrays: Vec<(Pos, Range)> = vec![];
    let mut next_row = 0;
    for r in kid(root, "sheetData").into_iter().flat_map(|n| kids(n, "row")) {
        let row = attr::<u32>(r, "r").map_or(next_row, |x| x.max(1) - 1);
        if row >= MAX_ROWS {
            break;
        }
        next_row = row + 1;
        if let Some(h) = attr::<f32>(r, "ht") {
            let px = (h * 4.0 / 3.0).round().clamp(2.0, 1000.0);
            // Excel's 20 px default is a little tight for our font.
            if flag(r, "customHeight") || px > DEFAULT_ROW_H {
                s.row_h.insert(row, px);
            }
        }
        if flag(r, "hidden") {
            s.hidden_rows.insert(row);
        }
        if flag(r, "customFormat")
            && let Some(st) = attr::<usize>(r, "s").and_then(style)
        {
            s.row_style.insert(row, st);
        }
        let mut next_col = 0;
        for c in kids(r, "c") {
            let p = c.attribute("r").and_then(range).map_or(Pos::new(row, next_col), |r| r.start);
            if p.col >= MAX_COLS {
                break;
            }
            next_col = p.col + 1;
            let si = attr::<usize>(c, "s").unwrap_or(0);
            let v = kid(c, "v").and_then(|v| v.text()).unwrap_or("");
            let mut val = match c.attribute("t") {
                Some("s") => v.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).map(|t| Value::Text(t.clone())),
                Some("inlineStr") => kid(c, "is").map(|n| Value::text(rich(n))),
                Some("str") => Some(Value::text(unescape(v))),
                Some("b") => Some(Value::Bool(v.trim() == "1")),
                Some("e") => Some(Value::Err(ErrKind::parse(v.trim()).unwrap_or(ErrKind::Value))),
                Some("d") => Some(crate::numfmt::parse_input(v).0),
                _ => v.trim().parse().ok().map(Value::Num),
            };
            let st = style(si).or_else(|| {
                (s.row_style.contains_key(&p.row) || s.col_style.contains_key(&p.col)).then(|| default_style().clone())
            });
            if date1904
                && let (Some(Value::Num(n)), Some(x)) = (&mut val, &st)
                && crate::numfmt::is_date(&x.fmt)
            {
                *n += 1462.0;
            }
            let mut content = match &val {
                Some(v) if !v.is_empty() => Content::Value(v.clone()),
                _ => Content::Empty,
            };
            if let Some(f) = kid(c, "f") {
                let txt = clean_formula(f.text().unwrap_or(""));
                match f.attribute("t") {
                    Some("shared") => {
                        let id = attr::<u32>(f, "si").unwrap_or(0);
                        if !txt.is_empty() {
                            let x = Arc::new(restore(&txt, val.clone()));
                            master.insert(id, (p, x.clone()));
                            content = Content::Formula(x);
                        } else if let Some((o, x)) = master.get(&id) {
                            let n = x.translate(p.row as i64 - o.row as i64, p.col as i64 - o.col as i64);
                            content = Content::Formula(if x.cached.is_some() { Arc::new(restore(&n.text, val.clone())) } else { n });
                        }
                    }
                    Some("dataTable") => {
                        warn.insert("What-if data tables (kept as values)");
                    }
                    k => {
                        if !txt.is_empty() {
                            content = Content::Formula(Arc::new(restore(&txt, val.clone())));
                        }
                        if k == Some("array")
                            && let Some(r) = f.attribute("ref").and_then(range)
                        {
                            arrays.push((p, r));
                        }
                    }
                }
            }
            // Error constants are stored as formulas such as =#N/A.
            if let Content::Formula(f) = &content
                && let crate::formula::Expr::Lit(e @ Value::Err(_)) = &f.ast
                && f.cached.is_none()
            {
                content = Content::Value(e.clone());
            }
            if matches!(&content, Content::Formula(f) if f.cached.is_some()) {
                warn.insert("Some formulas (they keep their last result but do not recalculate)");
            }
            if content != Content::Empty || st.is_some() {
                s.cells.insert(p, Cell { content, style: st });
            }
        }
    }
    // The other cells of an array formula are results, not input.
    for (p, r) in arrays {
        if matches!(s.content(p), Content::Formula(f) if f.cached.is_none()) {
            for q in r.iter().take(1_000_000).filter(|q| *q != p) {
                if matches!(s.content(q), Content::Value(_)) {
                    s.set_content(q, Content::Empty);
                }
            }
        }
    }
    s.merges = kid(root, "mergeCells")
        .into_iter()
        .flat_map(|n| kids(n, "mergeCell"))
        .filter_map(|m| range(m.attribute("ref")?))
        .filter(|r| !r.is_cell())
        .collect();
    if let Some(f) = kid(root, "autoFilter")
        && let Some(r) = f.attribute("ref").and_then(range)
    {
        let mut flt = Filter { range: r, excluded: BTreeMap::new() };
        if kids(f, "filterColumn").next().is_some() {
            // Keep the hidden rows as filtered rows and derive what was left out.
            let hidden: Vec<u32> =
                s.hidden_rows.iter().copied().filter(|x| *x > r.start.row && *x <= r.end.row).collect();
            for x in &hidden {
                s.hidden_rows.remove(x);
                s.filtered_rows.insert(*x);
            }
            for fc in kids(f, "filterColumn") {
                let c = r.start.col + attr::<u32>(fc, "colId").unwrap_or(0);
                let Some(fs) = kid(fc, "filters") else {
                    warn.insert("Advanced filter conditions");
                    continue;
                };
                let keep: BTreeSet<String> =
                    kids(fs, "filter").filter_map(|x| x.attribute("val")).map(|x| x.to_lowercase()).collect();
                let mut out = BTreeSet::new();
                for x in &hidden {
                    if let Content::Value(v) = s.content(Pos::new(*x, c)) {
                        let t = crate::numfmt::format(v, &s.style(Pos::new(*x, c)).fmt).text;
                        if !keep.contains(&t.to_lowercase()) {
                            out.insert(t);
                        }
                    }
                }
                flt.excluded.insert(c, out);
            }
        }
        s.filter = Some(flt);
    }
    for cf in kids(root, "conditionalFormatting") {
        let ranges: Vec<Range> = cf.attribute("sqref").unwrap_or("").split(' ').filter_map(range).collect();
        for rule in kids(cf, "cfRule") {
            match cond_rule(rule, col) {
                Some(k) => {
                    let d = attr::<usize>(rule, "dxfId").and_then(|i| sty.dxfs.get(i)).cloned().unwrap_or_default();
                    for r in &ranges {
                        s.cond.push(CondFmt { range: *r, rule: k.clone(), fill: d.fill, color: d.color, bold: d.bold });
                    }
                }
                None => {
                    warn.insert("Some conditional formats");
                }
            }
        }
    }
    for dv in kid(root, "dataValidations").into_iter().flat_map(|n| kids(n, "dataValidation")) {
        let f = |t| kid(dv, t).and_then(|n| n.text()).unwrap_or("").to_string();
        let (a, b) = (f("formula1"), f("formula2"));
        let (lo, hi) = (a.parse::<f64>().ok(), b.parse::<f64>().ok());
        const BIG: f64 = 1e15;
        let bounds = match (dv.attribute("operator").unwrap_or("between"), lo, hi) {
            ("between", Some(a), Some(b)) => Some((a, b)),
            ("greaterThanOrEqual", Some(a), _) => Some((a, BIG)),
            ("lessThanOrEqual", Some(a), _) => Some((-BIG, a)),
            ("equal", Some(a), _) => Some((a, a)),
            _ => None,
        };
        let kind = match (dv.attribute("type"), bounds) {
            (Some("list"), _) => Some(match a.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
                Some(t) => ValidKind::List(t.split(',').map(|x| x.trim().to_string()).collect()),
                None => ValidKind::ListRange(clean_formula(&a)),
            }),
            (Some("whole"), Some((a, b))) => Some(ValidKind::Whole(a, b)),
            (Some("decimal"), Some((a, b))) => Some(ValidKind::Decimal(a, b)),
            (Some("textLength"), Some((a, b))) => Some(ValidKind::TextLength(a.max(0.0) as u32, b as u32)),
            (None | Some("none"), _) => continue,
            _ => None,
        };
        match kind {
            Some(k) => {
                for r in dv.attribute("sqref").unwrap_or("").split(' ').filter_map(range) {
                    s.validations.push(Validation { range: r, kind: k.clone() });
                }
            }
            None => {
                warn.insert("Some data validation rules");
            }
        }
    }
    if kid(root, "sheetProtection").is_some() {
        warn.insert("Sheet protection");
    }
}

fn cond_rule(r: Node, col: &Colors) -> Option<Rule> {
    let f: Vec<String> = kids(r, "formula").map(|n| clean_formula(n.text().unwrap_or(""))).collect();
    let n = |i: usize| f.get(i)?.parse::<f64>().ok();
    let colors = |t: Node| -> Vec<Rgb> { kids(t, "color").filter_map(|c| col.get(Some(c))).collect() };
    Some(match r.attribute("type")? {
        "cellIs" => match r.attribute("operator")? {
            "greaterThan" => Rule::Greater(n(0)?),
            "lessThan" => Rule::Less(n(0)?),
            "between" => Rule::Between(n(0)?, n(1)?),
            "equal" => {
                let t = f.first()?;
                match t.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
                    Some(t) => Rule::Equal(t.replace("\"\"", "\"")),
                    None => Rule::Equal(n(0)?.to_string()),
                }
            }
            _ => return None,
        },
        "containsText" => Rule::Contains(r.attribute("text")?.to_string()),
        "duplicateValues" => Rule::Duplicate,
        "uniqueValues" => Rule::Unique,
        "top10" if !flag(r, "percent") => {
            let k = attr(r, "rank")?;
            if flag(r, "bottom") { Rule::Bottom(k) } else { Rule::Top(k) }
        }
        "aboveAverage" if r.attribute("stdDev").is_none() && !flag(r, "equalAverage") => {
            if matches!(r.attribute("aboveAverage"), Some("0" | "false")) { Rule::BelowAverage } else { Rule::AboveAverage }
        }
        "expression" => {
            Formula::new(f.first()?).ok()?;
            Rule::Formula(f[0].clone())
        }
        "colorScale" => Rule::Scale(colors(kid(r, "colorScale")?)).valid()?,
        "dataBar" => Rule::DataBar(*colors(kid(r, "dataBar")?).first()?),
        _ => return None,
    })
}

impl Rule {
    fn valid(self) -> Option<Rule> {
        match &self {
            Rule::Scale(c) if c.len() < 2 => None,
            _ => Some(self),
        }
    }
}

fn drawing(
    s: &mut Sheet,
    z: &mut Zip,
    text: &str,
    dr: &HashMap<String, (String, String)>,
    ids: &HashMap<String, SheetId>,
    warn: &mut BTreeSet<&'static str>,
) -> Result<(), String> {
    const EMU: f64 = 9525.0;
    let d = doc(text)?;
    for a in d.root_element().children().filter(|n| n.is_element()) {
        let corner = |t: &'static str| -> Option<(f64, f64)> {
            let n = kid(a, t)?;
            let v = |t| kid(n, t).and_then(|x| x.text()).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
            let (c, r) = (v("col").min(16_000.0) as u32, v("row").min(1_000_000.0) as u32);
            let x: f64 = (0..c).map(|i| s.col_width(i) as f64).sum();
            let extra: f64 = s.row_h.iter().filter(|k| *k.0 < r).map(|(k, _)| s.row_height(*k) as f64 - DEFAULT_ROW_H as f64).sum();
            Some((x + v("colOff") / EMU, r as f64 * DEFAULT_ROW_H as f64 + extra + v("rowOff") / EMU))
        };
        let Some(c) = deep(a, "chart").next().and_then(rel_id).and_then(|id| dr.get(id)) else {
            if deep(a, "pic").next().is_some() || deep(a, "sp").next().is_some() {
                warn.insert("Pictures and shapes");
            }
            continue;
        };
        let (x, y) = corner("from").unwrap_or((40.0, 40.0));
        let (w, h) = match (corner("to"), kid(a, "ext")) {
            (Some(t), _) => (t.0 - x, t.1 - y),
            (_, Some(e)) => (attr::<f64>(e, "cx").unwrap_or(4e6) / EMU, attr::<f64>(e, "cy").unwrap_or(3e6) / EMU),
            _ => (480.0, 300.0),
        };
        let chart = part(z, &c.1).and_then(|t| chart(&t, ids, s.id));
        match chart {
            Some(mut c) => {
                c.id = s.charts.len() as u64 + 1;
                (c.x, c.y, c.w, c.h) = (x, y, w.max(120.0) as f32, h.max(80.0) as f32);
                s.charts.push(c);
            }
            None => {
                warn.insert("Some charts");
            }
        }
    }
    Ok(())
}

fn chart(t: &str, ids: &HashMap<String, SheetId>, own: SheetId) -> Option<Chart> {
    let d = doc(t).ok()?;
    let plot = deep(d.root(), "plotArea").next()?;
    let mut types = plot.children().filter(|n| n.tag_name().name().ends_with("Chart"));
    let c = types.next()?;
    if types.next().is_some() {
        return None;
    }
    let val = |t: &'static str| kid(c, t).and_then(|n| n.attribute("val"));
    let stacked = val("grouping") == Some("stacked");
    let kind = match c.tag_name().name() {
        "barChart" if val("barDir") == Some("bar") => ChartKind::Bar,
        "barChart" if stacked => ChartKind::StackedColumn,
        "barChart" => ChartKind::Column,
        "lineChart" => ChartKind::Line,
        "areaChart" => ChartKind::Area,
        "scatterChart" => ChartKind::Scatter,
        "pieChart" => ChartKind::Pie,
        "doughnutChart" => ChartKind::Doughnut,
        _ => return None,
    };
    let sheet_ref = |n: Option<Node>| {
        let f = deep(n?, "f").next()?.text()?.to_string();
        let r = parse_full_ref(&f)?;
        let id = r.sheet.as_ref().map_or(Some(own), |s| ids.get(&s.to_lowercase()).copied())?;
        Some((id, r.range()))
    };
    let series: Vec<Series> = kids(c, "ser")
        .filter_map(|x| {
            let tx = kid(x, "tx");
            let name = tx.and_then(|t| deep(t, "v").next()).and_then(|v| v.text()).unwrap_or("").to_string();
            Some(Series {
                name,
                name_ref: sheet_ref(tx).map(|(i, r)| (i, r.start)),
                cats: sheet_ref(kid(x, "cat").or(kid(x, "xVal"))),
                vals: sheet_ref(kid(x, "val").or(kid(x, "yVal")))?,
            })
        })
        .collect();
    if series.is_empty() {
        return None;
    }
    let title = deep(d.root(), "chart")
        .next()
        .and_then(|c| kid(c, "title"))
        .map(|t| deep(t, "t").filter_map(|n| n.text()).collect::<String>())
        .unwrap_or_default();
    Some(Chart { id: 0, kind, title, series, x: 0.0, y: 0.0, w: 0.0, h: 0.0 })
}
