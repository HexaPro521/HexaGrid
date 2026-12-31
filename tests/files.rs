//! Structural edits, copy and paste, and file round trips.

use hexagrid::engine::Engine;
use hexagrid::formula::{Formula, parse_ref};
use hexagrid::model::*;
use hexagrid::ops::{self, Axis, PasteMode, Shift};
use hexagrid::{io, numfmt};
use std::sync::Arc;

fn rg(a: &str) -> Range {
    parse_ref(a).unwrap().range()
}
fn at(a: &str) -> Pos {
    rg(a).start
}
fn book(cells: &[(&str, &str)]) -> Workbook {
    let mut wb = Workbook::default();
    for (a, t) in cells {
        ops::enter(&mut wb.sheets[0], at(a), t).unwrap();
    }
    wb
}
fn text(wb: &Workbook, a: &str) -> String {
    wb.sheets[0].edit_text(at(a))
}
fn val(wb: &Workbook, a: &str) -> String {
    Engine::new(wb).value(wb, 1, at(a)).plain()
}
fn shift(wb: &mut Workbook, axis: Axis, line: u32, count: i64) {
    ops::shift_lines(wb, 1, Shift { axis, at: line, count }).unwrap();
}

#[test]
fn insert_and_delete_lines() {
    let mut wb = book(&[("A1", "1"), ("A2", "2"), ("A3", "3"), ("B1", "=SUM(A1:A3)"), ("B3", "=$A$3*2"), ("C1", "=SUM(A:A)")]);
    shift(&mut wb, Axis::Row, 1, 2);
    assert_eq!((text(&wb, "B1"), text(&wb, "B5")), ("=SUM(A1:A5)".into(), "=$A$5*2".into()));
    shift(&mut wb, Axis::Row, 1, -2);
    assert_eq!((text(&wb, "B1"), text(&wb, "B3")), ("=SUM(A1:A3)".into(), "=$A$3*2".into()));
    shift(&mut wb, Axis::Row, 0, -1);
    assert_eq!(text(&wb, "B2"), "=$A$2*2");
    let mut wb = book(&[("A1", "1"), ("B1", "=A1+1"), ("C1", "=B1"), ("D1", "=SUM(A1:C1)")]);
    shift(&mut wb, Axis::Col, 1, -1);
    assert_eq!((text(&wb, "B1"), text(&wb, "C1")), ("=#REF!".into(), "=SUM(A1:B1)".into()));
    // Content at the last row must not fall off the sheet.
    let mut wb = book(&[("A1048576", "x")]);
    assert!(ops::shift_lines(&mut wb, 1, Shift { axis: Axis::Row, at: 0, count: 1 }).is_err());
}

#[test]
fn copy_cut_and_fill() {
    let mut wb = book(&[("A1", "1"), ("A2", "2"), ("B1", "=A1*$A$1"), ("D1", "=B1+A2")]);
    let e = Engine::new(&wb);
    let clip = ops::copy(&wb, &e, 1, rg("B1"), false).unwrap();
    assert_eq!(clip.text, "1\r\n");
    let r = ops::paste(&mut wb, &clip, 1, rg("B2:B4"), PasteMode::All).unwrap();
    assert_eq!((r, text(&wb, "B4")), (rg("B2:B4"), "=A4*$A$1".into()));
    ops::paste(&mut wb, &clip, 1, rg("F1"), PasteMode::Values).unwrap();
    assert_eq!(text(&wb, "F1"), "1");

    // Cut: formulas elsewhere follow the cell, and the cell keeps its references.
    let clip = ops::copy(&wb, &e, 1, rg("B1"), true).unwrap();
    ops::paste(&mut wb, &clip, 1, rg("H9"), PasteMode::All).unwrap();
    assert_eq!((text(&wb, "H9"), text(&wb, "D1"), text(&wb, "B1")), ("=A1*$A$1".into(), "=H9+A2".into(), "".into()));
    let id = wb.add_sheet(1);
    let clip = ops::copy(&wb, &Engine::new(&wb), 1, rg("H9"), true).unwrap();
    ops::paste(&mut wb, &clip, id, rg("A1"), PasteMode::All).unwrap();
    assert_eq!(wb.sheets[1].edit_text(at("A1")), "=Sheet1!A1*Sheet1!$A$1");
    assert_eq!(text(&wb, "D1"), "=Sheet2!A1+A2");

    let mut wb = book(&[("A1", "1"), ("A2", "3"), ("B1", "Mon"), ("C1", "Item 09"), ("D1", "2024-01-31"), ("E1", "=A1"), ("F1", "5")]);
    let s = &mut wb.sheets[0];
    ops::fill(s, rg("A1:A2"), rg("A1:A5"), false);
    ops::fill(s, rg("B1:F1"), rg("B1:F4"), false);
    assert_eq!((text(&wb, "A5"), text(&wb, "B4"), text(&wb, "C2")), ("9".into(), "Thu".into(), "Item 10".into()));
    assert_eq!((text(&wb, "D2"), text(&wb, "E4"), text(&wb, "F4")), ("2024-02-01".into(), "=A4".into(), "5".into()));
}

#[test]
fn sort_filter_duplicates_find() {
    let mut wb = book(&[
        ("A1", "Name"), ("B1", "Qty"), ("C1", "Double"),
        ("A2", "pear"), ("B2", "3"), ("C2", "=B2*2"),
        ("A3", "fig"), ("B3", "1"), ("C3", "=B3*2"),
        ("A4", "apple"), ("B4", "2"), ("C4", "=B4*2"),
        ("A5", "fig"), ("B5", "1"), ("C5", "=B5*2"),
    ]);
    let e = Engine::new(&wb);
    assert_eq!(ops::region(&wb.sheets[0], at("B3")), rg("A1:C5"));
    assert!(ops::has_header(&wb, &e, &wb.sheets[0], rg("A1:C5")));
    ops::sort_rows(&mut wb, &e, 1, rg("A2:C5"), &[(1, true), (0, false)]).unwrap();
    assert_eq!([2, 3, 4, 5].map(|r| val(&wb, &format!("A{r}"))).join(" "), "pear apple fig fig");
    assert_eq!((text(&wb, "C3"), val(&wb, "C3")), ("=B3*2".into(), "4".into()));

    let e = Engine::new(&wb);
    let excluded = [(0, ["fig".to_string()].into())].into();
    wb.sheets[0].filter = Some(Filter { range: rg("A1:C5"), excluded });
    ops::apply_filter(&mut wb, &e, 1);
    assert_eq!(wb.sheets[0].filtered_rows.iter().copied().collect::<Vec<_>>(), vec![3, 4]);
    let old = wb.clone();
    ops::enter(&mut wb.sheets[0], at("E1"), "=SUBTOTAL(9,B2:B5)").unwrap();
    let mut e = Engine::new(&old);
    e.sync(&old, &wb);
    assert_eq!(e.value(&wb, 1, at("E1")).plain(), "5");
    assert_eq!(ops::copy(&wb, &e, 1, rg("A1:A5"), false).unwrap().text, "Name\r\npear\r\napple\r\n");

    wb.sheets[0].filter = None;
    assert_eq!(ops::remove_duplicates(&mut wb, &e, 1, rg("A1:C5"), true), 1);
    assert_eq!((val(&wb, "A4"), val(&wb, "A5")), ("fig".into(), "".into()));

    let o = ops::FindOpts { text: "P".into(), ..Default::default() };
    let hits = ops::find_all(&wb, &Engine::new(&wb), 1, &o);
    assert_eq!(hits.iter().map(|h| h.1.name()).collect::<Vec<_>>(), ["A2", "A3"]);
    assert!(ops::replace_in(&mut wb.sheets[0], at("A3"), &o, "b"));
    assert_eq!(text(&wb, "A3"), "abble");
}

#[test]
fn clipboard_text() {
    assert_eq!(ops::split_tsv("a\tb\r\n1\t\"x\ny\"\r\n"), vec![vec!["a", "b"], vec!["1", "x\ny"]]);
    let mut wb = book(&[]);
    let r = ops::paste_text(&mut wb.sheets[0], rg("B2"), "1\t=B2*2\n$5\ttext").unwrap();
    assert_eq!((r, val(&wb, "C2"), val(&wb, "B3")), (rg("B2:C3"), "2".into(), "5".into()));
}

/// A workbook that uses every feature the file formats store.
fn rich() -> Workbook {
    let mut wb = book(&[
        ("A1", "Region"), ("B1", "Sales"), ("A2", "North & <South>"), ("B2", "1234.5"), ("A3", "  spaced "), ("B3", "20"),
        ("A4", "TRUE"), ("B4", "=SUM(B2:B3)"), ("C1", "2024-02-29"), ("C2", "=SORT(B2:B3)"), ("C4", "=SUM(C2#)"),
        ("D1", "=LET(a,2,a*B3)"), ("D2", "=XLOOKUP(20,B2:B3,A2:A3)"), ("D3", "=1/0"), ("D4", "=\"a\"&\"b\""), ("E1", "'007"),
        ("F1", "=STDEV.S(B2:B3)"), ("F2", "=my_rate*2"), ("F3", "#N/A"), ("A9", "zürich €"),
    ]);
    wb.names.insert("MY_RATE".into(), Formula::arc("Sheet1!$B$3").unwrap());
    let id = wb.add_sheet(1);
    ops::rename_sheet(&mut wb, id, "It's 2nd");
    ops::enter(wb.sheet_mut(id).unwrap(), at("A1"), "=Sheet1!B4").unwrap();
    let s = &mut wb.sheets[0];
    let style = Style {
        bold: true, italic: true, underline: true, strike: true, wrap: true, size: 145,
        color: Some([200, 10, 30]), fill: Some([250, 240, 10]), h: HAlign::Center, v: VAlign::Top,
        fmt: "#,##0.00".into(),
        borders: [Some(Border { thick: true, color: [1, 2, 3] }), None, Some(Border { thick: false, color: [9, 9, 9] }), None],
    };
    s.set_style(at("B2"), Arc::new(style));
    s.col_style.insert(7, Arc::new(Style { fmt: "0.0%".into(), v: VAlign::Bottom, ..Style::default() }));
    s.col_w.insert(0, 140.0);
    s.row_h.insert(1, 40.0);
    s.hidden_rows.insert(20);
    s.hidden_cols.insert(12);
    s.merges.push(rg("A7:B8"));
    s.set_content(at("A7"), Content::Value(Value::text("merged")));
    s.freeze = (1, 1);
    s.gridlines = false;
    s.tab_color = Some([0, 128, 90]);
    s.notes.insert(at("B3"), Arc::from("check this"));
    s.filter = Some(Filter { range: rg("A1:B4"), excluded: Default::default() });
    let fmt = |rule| CondFmt { range: rg("B2:B4"), rule, fill: Some([255, 200, 200]), color: None, bold: true };
    s.cond = [
        Rule::Greater(100.0), Rule::Between(1.0, 5.0), Rule::Equal("x".into()), Rule::Contains("or".into()), Rule::Duplicate,
        Rule::Top(3), Rule::BelowAverage, Rule::Formula("$B2>10".into()),
    ]
    .map(fmt)
    .to_vec();
    for rule in [Rule::Scale(vec![[255, 0, 0], [255, 255, 0], [0, 255, 0]]), Rule::DataBar([10, 120, 200])] {
        s.cond.push(CondFmt { range: rg("B2:B4"), rule, fill: None, color: None, bold: false });
    }
    s.validations = vec![
        Validation { range: rg("G1:G9"), kind: ValidKind::List(vec!["yes".into(), "no".into()]) },
        Validation { range: rg("H1"), kind: ValidKind::Whole(1.0, 9.0) },
        Validation { range: rg("I1"), kind: ValidKind::ListRange("$A$2:$A$4".into()) },
    ];
    s.charts.push(Chart {
        id: 1, kind: ChartKind::Line, title: "Sales".into(), x: 300.0, y: 120.0, w: 400.0, h: 240.0,
        series: vec![Series { name: "".into(), name_ref: Some((1, at("B1"))), cats: Some((1, rg("A2:A3"))), vals: (1, rg("B2:B3")) }],
    });
    wb
}

fn values(wb: &Workbook) -> Vec<String> {
    let e = Engine::new(wb);
    let mut v: Vec<String> = wb
        .sheets
        .iter()
        .flat_map(|s| s.cells.iter().filter(|c| c.1.content != Content::Empty).map(move |(p, _)| (s, *p)))
        .map(|(s, p)| format!("{}!{} {} = {}", s.name, p.name(), s.edit_text(p), numfmt::format(&e.value(wb, s.id, p), &s.style(p).fmt).text))
        .collect();
    v.sort();
    v
}

#[test]
fn native_round_trip_is_exact() {
    let wb = rich();
    let back = io::from_json(&io::to_json(&wb).unwrap()).unwrap();
    assert_eq!(back, wb);
    assert!(io::from_json(b"{}").is_err());
}

#[test]
fn xlsx_round_trip() {
    let wb = rich();
    let dir = tempdir("xlsx");
    let path = dir.join("book.xlsx");
    io::save(&path, &wb, &Engine::new(&wb), 1, b',').unwrap();

    // New functions need their prefixes, or Excel shows #NAME?.
    let mut z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut z.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut xml).unwrap();
    for t in ["_xlfn._xlws.SORT(", "_xlfn.XLOOKUP(", "_xlfn.LET(_xlpm.a", "_xlfn.ANCHORARRAY(C2)", "_xlfn.STDEV.S("] {
        assert!(xml.contains(t), "{t} is missing in {xml}");
    }

    let l = io::load(&path).unwrap();
    assert_eq!(l.warnings, Vec::<String>::new());
    assert_eq!(values(&l.wb), values(&wb));
    let (a, b) = (&wb.sheets[0], &l.wb.sheets[0]);
    assert_eq!(b.style(at("B2")), a.style(at("B2")));
    assert_eq!(b.style(at("H50")).fmt, "0.0%");
    assert_eq!((b.col_width(0), b.col_width(1), b.row_height(1)), (140.0, DEFAULT_COL_W, 40.0));
    assert!(b.hidden_rows.contains(&20) && b.hidden_cols.contains(&12));
    assert_eq!((&b.merges, b.freeze, b.gridlines, b.tab_color), (&a.merges, a.freeze, a.gridlines, a.tab_color));
    assert_eq!((&b.notes, &b.filter, &b.validations), (&a.notes, &a.filter, &a.validations));
    assert_eq!(b.cond, a.cond);
    let (c, d) = (&a.charts[0], &b.charts[0]);
    assert_eq!((d.kind, &d.title, &d.series[0].vals, &d.series[0].cats, &d.series[0].name_ref), (c.kind, &c.title, &c.series[0].vals, &c.series[0].cats, &c.series[0].name_ref));
    assert!((c.x - d.x).abs() < 2.0 && (c.y - d.y).abs() < 2.0 && (c.w - d.w).abs() < 2.0 && (c.h - d.h).abs() < 2.0, "{d:?}");
    assert_eq!(l.wb.names["MY_RATE"].text, "Sheet1!$B$3");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_formulas_keep_their_result() {
    let f = io::restore("SUM(Table1[Qty])", Some(Value::Num(42.0)));
    let g = io::restore("CUBEVALUE(1)", Some(Value::Num(7.0)));
    let mut wb = Workbook::default();
    wb.sheets[0].set_content(at("A1"), Content::Formula(Arc::new(f)));
    wb.sheets[0].set_content(at("A2"), Content::Formula(Arc::new(g)));
    assert_eq!((val(&wb, "A1"), val(&wb, "A2"), text(&wb, "A1")), ("42".into(), "7".into(), "=SUM(Table1[Qty])".into()));
}

#[test]
fn csv_files() {
    let wb = io::from_csv("id;name;note\n007;\"a;b\";\"two\nlines\"\n\n8;;1,234\n", false, "my:file");
    assert_eq!(wb.sheets[0].name, "myfile");
    assert_eq!((val(&wb, "A2"), val(&wb, "B2"), val(&wb, "C2")), ("007".into(), "a;b".into(), "two\nlines".into()));
    assert_eq!(val(&wb, "C3"), "1234");
    let dir = tempdir("csv");
    let p = dir.join("x.csv");
    io::save(&p, &wb, &Engine::new(&wb), 1, b',').unwrap();
    let back = io::load(&p).unwrap().wb;
    assert_eq!((val(&back, "A2"), val(&back, "C2"), val(&back, "C3")), ("007".into(), "two\nlines".into(), "1234".into()));
    assert_eq!(io::decode(b"caf\xe9 \x80"), "café €");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn damaged_files_give_errors() {
    let dir = tempdir("bad");
    for (n, b) in [("a.xlsx", &b"not a zip"[..]), ("b.hexa", b"{"), ("b.hexagrid", b"{"), ("c.xls", b"x")] {
        std::fs::write(dir.join(n), b).unwrap();
        assert!(io::load(&dir.join(n)).is_err(), "{n}");
    }
    assert!(io::load(&dir.join("missing.csv")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

fn tempdir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("hexagrid-test-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn large_sheet_stays_fast() {
    use std::time::Instant;
    let mut wb = Workbook::default();
    let s = &mut wb.sheets[0];
    for r in 0..100_000u32 {
        s.set_content(Pos::new(r, 0), Content::Value(Value::Num(r as f64)));
        let f = Formula::new(&format!("A{}*2", r + 1)).unwrap();
        s.set_content(Pos::new(r, 1), Content::Formula(Arc::new(f)));
    }
    ops::enter(s, at("D1"), "=SUM(B:B)").unwrap();
    let t = Instant::now();
    let mut e = Engine::new(&wb);
    let full = t.elapsed();
    let old = wb.clone();
    ops::enter(&mut wb.sheets[0], at("A1"), "10").unwrap();
    let t = Instant::now();
    e.sync(&old, &wb);
    let one = t.elapsed();
    assert_eq!(e.value(&wb, 1, at("D1")).plain(), "9999900020");
    println!("full {full:?}, one edit {one:?}");
    assert!(one < full / 2, "full {full:?}, one edit {one:?}");
}

/// 32-bit programs must refuse what would use up their memory.
#[test]
#[cfg(target_pointer_width = "32")]
fn too_large_files_are_refused() {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    z.start_file("xl/worksheets/sheet1.xml", zip::write::SimpleFileOptions::default()).unwrap();
    let blank = vec![b' '; 1 << 20];
    (0..129).for_each(|_| z.write_all(&blank).unwrap());
    let b = z.finish().unwrap().into_inner();
    let e = hexagrid::io::read(std::path::Path::new("a.xlsx"), &b).unwrap_err();
    assert!(e.contains("64-bit"), "{e}");
}

#[test]
fn tiny_charts_live_in_excel_files() {
    let mut wb = Workbook::default();
    let s = &mut wb.sheets[0];
    for (i, n) in [3.0, -1.0, 4.0, 1.0, 5.0].into_iter().enumerate() {
        s.set_content(Pos::new(0, i as u32), Content::Value(Value::Num(n)));
        s.set_content(Pos::new(1, i as u32), Content::Value(Value::Num(n * n)));
    }
    let all = [("G1", "SPARKLINE(A1:E1)"), ("G2", "SPARKLINE(A2:E2,\"column\")"), ("H1", "SPARKLINE(A1:E1,\"winloss\")"), ("H2", "SPARKLINE($A$1:$A$2)")];
    for (p, f) in all {
        s.set_content(at(p), Content::Formula(Arc::new(io::restore(f, None))));
    }
    assert_eq!((val(&wb, "G1"), val(&wb, "H1")), ("▆▁▇▃█".into(), "█▁███".into()));
    let dir = tempdir("spark");
    let path = dir.join("book.xlsx");
    io::save(&path, &wb, &Engine::new(&wb), 1, b',').unwrap();
    let mut xml = String::new();
    let mut z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    std::io::Read::read_to_string(&mut z.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut xml).unwrap();
    assert!(xml.contains("sparklineGroup") && !xml.contains("SPARKLINE("), "{xml}");
    let l = io::load(&path).unwrap();
    assert_eq!(l.warnings, Vec::<String>::new());
    for (p, f) in all {
        assert_eq!(text(&l.wb, p).replace('$', ""), format!("={f}").replace('$', ""));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
