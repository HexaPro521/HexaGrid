//! Formula language, functions, recalculation and number formats.

use hexagrid::engine::Engine;
use hexagrid::model::*;
use hexagrid::{functions, numfmt, ops};

fn book(cells: &[(&str, &str)]) -> (Workbook, Engine) {
    let mut wb = Workbook::default();
    for (a, t) in cells {
        put(&mut wb, a, t);
    }
    let e = Engine::new(&wb);
    (wb, e)
}

fn at(a: &str) -> Pos {
    hexagrid::formula::parse_ref(a).unwrap().range().start
}

fn put(wb: &mut Workbook, a: &str, t: &str) {
    ops::enter(&mut wb.sheets[0], at(a), t).unwrap_or_else(|e| panic!("{t}: {e}"));
}

fn show(wb: &Workbook, e: &Engine, a: &str) -> String {
    e.value(wb, 1, at(a)).plain()
}

/// Evaluates one formula next to a small table.
fn calc(f: &str) -> String {
    let (wb, e) = book(&[
        ("A1", "1"), ("A2", "2"), ("A3", "3"), ("A4", "4"),
        ("B1", "apple"), ("B2", "pear"), ("B3", "fig"), ("B4", "Apple"),
        ("C1", "10"), ("C2", "20"), ("C3", "30"), ("C4", "40"),
        ("H1", f),
    ]);
    show(&wb, &e, "H1")
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    let bad: Vec<String> = cases
        .iter()
        .filter_map(|(f, want)| {
            let got = calc(f);
            let near = match (got.parse::<f64>(), want.parse::<f64>()) {
                (Ok(a), Ok(b)) => (a - b).abs() <= 1e-6 * b.abs().max(1.0),
                _ => got == *want,
            };
            (!near).then(|| format!("{f} gave {got}, expected {want}"))
        })
        .collect();
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

#[test]
fn operators() {
    check(&[
        ("=1+2*3", "7"), ("=-2^2", "4"), ("=2^3^2", "64"), ("=10%*50", "5"), ("=(1+2)*3", "9"),
        ("=\"a\"&1+1", "a2"), ("=1=1", "TRUE"), ("=\"A\"=\"a\"", "TRUE"), ("=2<>2", "FALSE"),
        ("=1/0", "#DIV/0!"), ("=\"x\"+1", "#VALUE!"), ("=\"3\"+1", "4"), ("=0.1+0.2-0.3", "0"),
        ("=nope", "#NAME?"), ("=NOPE(1)", "#NAME?"), ("=1<\"a\"", "TRUE"), ("=SUM(A1:A4", "10"), ("=Z99", "0"),
    ]);
}

#[test]
fn math_and_statistics() {
    check(&[
        ("=SUM(A1:A4,5)", "15"), ("=SUM(A:A)", "10"), ("=SUM(A1:C1)", "11"), ("=PRODUCT(A1:A4)", "24"),
        ("=ROUND(2.5,0)", "3"), ("=ROUND(1.005,2)", "1.01"), ("=ROUND(-2.5,0)", "-3"), ("=ROUNDUP(1.21,1)", "1.3"),
        ("=ROUND(1234,-2)", "1200"), ("=INT(-1.5)", "-2"), ("=TRUNC(-1.5)", "-1"), ("=MOD(-3,2)", "1"),
        ("=CEILING(4.1,2)", "6"), ("=FLOOR(4.9,2)", "4"), ("=MROUND(7,5)", "5"), ("=COMBIN(5,2)", "10"),
        ("=GCD(12,18)", "6"), ("=LCM(4,6)", "12"), ("=FACT(5)", "120"), ("=ROMAN(1994)", "MCMXCIV"),
        ("=DEC2HEX(255)", "FF"), ("=DEC2BIN(-1)", "1111111111"), ("=HEX2DEC(\"FF\")", "255"),
        ("=AVERAGE(A1:A4)", "2.5"), ("=MEDIAN(A1:A4)", "2.5"), ("=STDEV(A1:A4)", "1.2909944487"),
        ("=VAR.P(A1:A4)", "1.25"), ("=LARGE(A1:A4,2)", "3"), ("=SMALL(C1:C4,2)", "20"), ("=RANK(30,C1:C4)", "2"),
        ("=PERCENTILE(A1:A4,0.25)", "1.75"), ("=QUARTILE(A1:A4,3)", "3.25"), ("=CORREL(A1:A4,C1:C4)", "1"),
        ("=SLOPE(C1:C4,A1:A4)", "10"), ("=FORECAST(5,C1:C4,A1:A4)", "50"), ("=COUNT(A1:C4)", "8"),
        ("=COUNTA(A1:D4)", "12"), ("=COUNTBLANK(A1:D4)", "4"), ("=COUNTIF(B1:B4,\"apple\")", "2"),
        ("=COUNTIF(A1:A4,\">2\")", "2"), ("=COUNTIF(B1:B4,\"*p*\")", "3"), ("=SUMIF(B1:B4,\"apple\",C1:C4)", "50"),
        ("=SUMIFS(C1:C4,A1:A4,\">1\",B1:B4,\"<>fig\")", "60"), ("=AVERAGEIF(A1:A4,\"<=2\")", "1.5"),
        ("=MAXIFS(C1:C4,B1:B4,\"apple\")", "40"), ("=SUMPRODUCT(A1:A4,C1:C4)", "300"),
        ("=SUMPRODUCT((A1:A4>2)*C1:C4)", "70"), ("=NORM.S.DIST(1.96,TRUE)", "0.9750021"),
        ("=NORM.S.INV(0.975)", "1.959963985"), ("=BINOM.DIST(2,4,0.5,FALSE)", "0.375"),
        ("=MDETERM({1,2;3,4})", "-2"), ("=SUBTOTAL(9,A1:A4)", "10"), ("=AGGREGATE(14,6,A1:A4,1)", "4"),
    ]);
}

#[test]
fn logic_lookup_text() {
    check(&[
        ("=IF(A1>0,\"y\",\"n\")", "y"), ("=IF(FALSE,1/0,2)", "2"), ("=IFERROR(1/0,\"e\")", "e"),
        ("=IFNA(NA(),1)", "1"), ("=IFS(A1=2,\"a\",TRUE,\"b\")", "b"), ("=SWITCH(2,1,\"a\",2,\"b\",\"c\")", "b"),
        ("=SWITCH(9,1,\"a\",\"c\")", "c"), ("=AND(TRUE,1)", "TRUE"), ("=OR(FALSE,0)", "FALSE"), ("=XOR(1,1)", "FALSE"),
        ("=LET(x,2,y,x*3,x+y)", "8"), ("=VLOOKUP(3,A1:C4,3,FALSE)", "30"), ("=VLOOKUP(2.5,A1:C4,3)", "20"),
        ("=VLOOKUP(9,A1:C4,3,FALSE)", "#N/A"), ("=INDEX(A1:C4,2,3)", "20"), ("=INDEX(C1:C4,MATCH(\"fig\",B1:B4,0))", "30"),
        ("=XLOOKUP(\"pear\",B1:B4,C1:C4)", "20"), ("=XLOOKUP(\"kiwi\",B1:B4,C1:C4,\"none\")", "none"),
        ("=XLOOKUP(2.5,A1:A4,C1:C4,,-1)", "20"), ("=SUM(OFFSET(A1,1,0,2,1))", "5"), ("=INDIRECT(\"C\"&2)", "20"),
        ("=ADDRESS(2,3)", "$C$2"), ("=ROWS(A1:A4)", "4"), ("=ROW(A3)", "3"), ("=CHOOSE(2,\"a\",\"b\")", "b"),
        ("=LEFT(\"hello\",2)", "he"), ("=RIGHT(\"hello\",3)", "llo"), ("=MID(\"hello\",2,3)", "ell"),
        ("=LEN(\"héé\")", "3"), ("=PROPER(\"ann lee\")", "Ann Lee"), ("=TRIM(\"  a   b \")", "a b"),
        ("=SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)", "a-b+c"), ("=FIND(\"l\",\"hello\")", "3"), ("=SEARCH(\"L?O\",\"hello\")", "3"),
        ("=TEXT(1234.5,\"#,##0.00\")", "1,234.50"), ("=TEXTJOIN(\"-\",TRUE,B1:B3)", "apple-pear-fig"),
        ("=CONCAT(A1:A4)", "1234"), ("=REPT(\"ab\",3)", "ababab"), ("=TEXTBEFORE(\"a@b\",\"@\")", "a"),
        ("=VALUE(\"$1,200.50\")", "1200.5"), ("=EXACT(\"a\",\"A\")", "FALSE"), ("=REPLACE(\"abcd\",2,2,\"X\")", "aXd"),
    ]);
}

#[test]
fn dates_and_finance() {
    check(&[
        ("=DATE(2024,2,29)", "45351"), ("=DATE(1900,1,1)", "1"), ("=DATE(2024,14,1)", "45689"),
        ("=YEAR(45351)", "2024"), ("=TEXT(EDATE(DATE(2024,1,31),1),\"yyyy-mm-dd\")", "2024-02-29"),
        ("=TEXT(EOMONTH(DATE(2024,1,15),0),\"d mmm yyyy\")", "31 Jan 2024"), ("=WEEKDAY(DATE(2024,1,1))", "2"),
        ("=WEEKDAY(DATE(2024,1,1),2)", "1"), ("=ISOWEEKNUM(DATE(2021,1,3))", "53"), ("=WEEKNUM(DATE(2024,1,8))", "2"),
        ("=DATEDIF(DATE(2020,5,20),DATE(2024,5,19),\"Y\")", "3"), ("=NETWORKDAYS(DATE(2024,1,1),DATE(2024,1,14))", "10"),
        ("=WORKDAY(DATE(2024,1,5),1)-DATE(2024,1,5)", "3"), ("=HOUR(0.75)", "18"), ("=DATEVALUE(\"2024-02-29\")", "45351"),
        ("=TEXT(0.5,\"h:mm AM/PM\")", "12:00 PM"), ("=YEARFRAC(DATE(2024,1,1),DATE(2024,7,1))", "0.5"),
        ("=PMT(0.05/12,360,200000)", "-1073.643246"), ("=FV(0.06/12,10,-200,-500,1)", "2581.403374"),
        ("=PV(0.08/12,240,500)", "-59777.145851"), ("=NPER(0.01,-100,-1000,10000)", "60.08212285"),
        ("=RATE(48,-200,8000)", "0.00770147"), ("=IPMT(0.1/12,1,36,8000)", "-66.6666667"),
        ("=NPV(0.1,-10000,3000,4200,6800)", "1188.443412"), ("=IRR({-70000,12000,15000,18000,21000,26000})", "0.086630948"),
        ("=SLN(30000,7500,10)", "2250"), ("=SYD(30000,7500,10,1)", "4090.909091"), ("=DDB(2400,300,10,1)", "480"),
        ("=EFFECT(0.0525,4)", "0.053542667"),
    ]);
}

#[test]
fn every_listed_function_is_implemented() {
    // Calls each function with the least number of arguments. #NAME? would
    // mean that the table lists a function that the dispatcher does not know.
    for f in functions::all() {
        let args: Vec<&str> = f
            .args
            .split(", ")
            .filter(|a| !a.is_empty() && !a.starts_with('[') && *a != "...")
            .map(|a| if a == "name1" { "x" } else { "1" })
            .collect();
        let got = calc(&format!("={}({})", f.name, args.join(",")));
        assert_ne!(got, "#NAME?", "{}", f.name);
    }
    assert!(functions::all().len() > 200);
}

#[test]
fn arrays_spill_and_update() {
    let (mut wb, mut e) = book(&[
        ("A1", "3"), ("A2", "1"), ("A3", "2"),
        ("C1", "=SORT(A1:A3)"), ("E1", "=SUM(C1:C3)"), ("F1", "=C2*10"), ("G1", "=SUM(C1#)"),
    ]);
    assert_eq!((show(&wb, &e, "C1"), show(&wb, &e, "C2"), show(&wb, &e, "C3")), ("1".into(), "2".into(), "3".into()));
    assert_eq!((show(&wb, &e, "E1"), show(&wb, &e, "F1"), show(&wb, &e, "G1")), ("6".into(), "20".into(), "6".into()));
    let mut step = |a: &str, t: &str| {
        let old = wb.clone();
        put(&mut wb, a, t);
        e.sync(&old, &wb);
        ["C1", "C2", "E1", "F1"].map(|x| show(&wb, &e, x)).join(" ")
    };
    assert_eq!(step("A2", "5"), "2 3 10 30");
    // A value in the way blocks the array, and removing it brings it back.
    assert_eq!(step("C2", "7"), "#SPILL! 7 #SPILL! 70");
    assert_eq!(step("C2", ""), "2 3 10 30");
    assert_eq!(step("C1", "=FILTER(A1:A3,A1:A3>2)"), "3 5 8 50");
    assert_eq!(step("C1", "=SEQUENCE(2,1,8)"), "8 9 17 90");
}

#[test]
fn incremental_matches_full_recalculation() {
    let mut wb = Workbook::default();
    for r in 1..=60 {
        put(&mut wb, &format!("A{r}"), &format!("{}", r * 7 % 13));
        put(&mut wb, &format!("B{r}"), &if r == 1 { "=A1".into() } else { format!("=B{}+A{r}", r - 1) });
        put(&mut wb, &format!("C{r}"), &format!("=SUM(B$1:B{r})/COUNT(A:A)"));
        put(&mut wb, &format!("D{r}"), &format!("=IF(A{r}>5,C{r},OFFSET(B{r},0,-1))"));
    }
    let mut e = Engine::new(&wb);
    for (a, t) in [("A1", "100"), ("A30", ""), ("B20", "=A20*2"), ("C5", "text"), ("B20", "=B19+A20"), ("A60", "-4")] {
        let old = wb.clone();
        put(&mut wb, a, t);
        e.sync(&old, &wb);
        let full = Engine::new(&wb);
        for p in wb.sheets[0].cells.keys() {
            assert_eq!(e.value(&wb, 1, *p), full.value(&wb, 1, *p), "{} after {a}={t}", p.name());
        }
    }
}

#[test]
fn cycles_and_deep_chains() {
    let (mut wb, mut e) = book(&[("A1", "=B1+1"), ("B1", "=A1+1"), ("C1", "=C1"), ("D1", "=A1")]);
    for a in ["A1", "B1", "C1", "D1"] {
        assert_eq!(show(&wb, &e, a), "#CIRC!", "{a}");
    }
    let old = wb.clone();
    put(&mut wb, "B1", "5");
    e.sync(&old, &wb);
    assert_eq!(show(&wb, &e, "D1"), "6");

    // A chain far deeper than the call stack.
    let mut wb = Workbook::default();
    put(&mut wb, "A1", "1");
    for r in 2..=50_000 {
        put(&mut wb, &format!("A{r}"), &format!("=A{}+1", r - 1));
    }
    let e = Engine::new(&wb);
    assert_eq!(show(&wb, &e, "A50000"), "50000");
}

#[test]
fn names_and_other_sheets() {
    let mut wb = Workbook::default();
    let id = wb.add_sheet(1);
    ops::rename_sheet(&mut wb, id, "My Data");
    ops::enter(wb.sheet_mut(id).unwrap(), at("A1"), "4").unwrap();
    wb.names.insert("RATE_A".into(), hexagrid::formula::Formula::arc("'My Data'!$A$1").unwrap());
    put(&mut wb, "A1", "='My Data'!A1*2+rate_a");
    assert_eq!(show(&wb, &Engine::new(&wb), "A1"), "12");
    ops::rename_sheet(&mut wb, id, "Data");
    assert_eq!(wb.sheets[0].edit_text(at("A1")), "=Data!A1*2+rate_a");
    assert_eq!(show(&wb, &Engine::new(&wb), "A1"), "12");
    ops::delete_sheet(&mut wb, id);
    assert_eq!(show(&wb, &Engine::new(&wb), "A1"), "#REF!");
}

#[test]
fn number_formats() {
    let f = |n: f64, c: &str| numfmt::format(&Value::Num(n), c).text;
    for (n, c, want) in [
        (1234567.891, "#,##0.00", "1,234,567.89"), (-5.0, "0.00;(0.00)", "(5.00)"), (0.0, "0;-0;\"zero\"", "zero"),
        (0.256, "0.0%", "25.6%"), (1234.0, "0.00E+00", "1.23E+03"), (0.00012, "0.0E+0", "1.2E-4"),
        (1500000.0, "0.0,,\"M\"", "1.5M"), (5.0, "000", "005"), (2.5, "# ?/?", "2 1/2"), (0.333333, "# ??/??", "1/3"),
        (1234.5, "$#,##0.00", "$1,234.50"), (-1234.5, "$#,##0.00", "-$1,234.50"), (1.005, "0.00", "1.01"),
        (45351.75, "yyyy-mm-dd hh:mm", "2024-02-29 18:00"), (45351.0, "dddd, mmmm d", "Thursday, February 29"),
        (1.5, "[h]:mm", "36:00"), (0.0423, "mm:ss.0", "00:54.7"), (123456789.0, "000-00-0000", "123-45-6789"),
        (1e15, "General", "1E+15"), (0.1, "General", "0.1"), (123456.789, "General", "123456.789"),
        (5.5, "0.0#", "5.5"), (12.0, "#.##", "12."), (-0.001, "0.00", "0.00"), (0.5, "#.0", ".5"),
    ] {
        assert_eq!(f(n, c), want, "{n} as {c}");
    }
    assert_eq!(numfmt::change_decimals("#,##0.00", 1, None), "#,##0.000");
    assert_eq!(numfmt::change_decimals("0.0%", -1, None), "0%");
    assert_eq!(numfmt::change_decimals("General", 1, Some(1.25)), "0.000");
}

#[test]
fn summary_tables() {
    let (mut wb, mut e) = book(&[
        ("A1", "City"), ("B1", "Year"), ("C1", "Sales"),
        ("A2", "Rome"), ("B2", "2025"), ("C2", "10"),
        ("A3", "oslo"), ("B3", "2024"), ("C3", "4"),
        ("A4", "ROME"), ("B4", "2024"), ("C4", "=C2*2"),
        ("B5", "2024"), ("C5", "1"),
        ("A6", "Oslo"), ("B6", "2024"), ("C6", "n/a"),
    ]);
    let range = Range::new(at("A1"), at("C6"));
    let id = wb.sheets[0].id;
    let mut make = |how, across| {
        let o = ops::Summary { source: id, range, header: true, by: vec![0], across, values: vec![(2, how)], size: (0, 0) };
        let old = wb.clone();
        let new = ops::summarize(&mut wb, &e, &o).unwrap();
        e.sync(&old, &wb);
        let s = wb.sheet(new).unwrap();
        (0..5).map(|r| (0..4).map(|c| ops::shown(&wb, &e, s, Pos::new(r, c))).collect::<Vec<_>>().join("|")).collect::<Vec<_>>()
    };
    use ops::Total::*;
    assert_eq!(make(Sum, Some(1)), ["City|2024|2025|Total", "oslo|4||4", "Rome|20|10|30", "(empty)|1||1", "Total|25|10|35"]);
    assert_eq!(make(Count, None), ["City|Count of Sales||", "oslo|2||", "Rome|2||", "(empty)|1||", "Total|5||"]);
    // The average of everything, not of the averages.
    assert_eq!(make(Average, None), ["City|Average of Sales||", "oslo|4||", "Rome|15||", "(empty)|1||", "Total|8.75||"]);
    assert_eq!(make(Largest, None)[2], "Rome|20||");
    let o = ops::Summary { range: Range::new(at("A1"), at("C1")), header: true, by: vec![0], across: None, values: vec![(2, Sum)], source: id, size: (0, 0) };
    assert!(ops::summarize(&mut wb, &e, &o).is_err());
}

#[test]
fn summaries_with_levels_that_stay_up_to_date() {
    use ops::Total::*;
    let (mut wb, mut e) = book(&[
        ("A1", "City"), ("B1", "Year"), ("C1", "Sales"),
        ("A2", "Rome"), ("B2", "2025"), ("C2", "10"),
        ("A3", "Oslo"), ("B3", "2024"), ("C3", "4"),
        ("A4", "Rome"), ("B4", "2024"), ("C4", "20"),
        ("A5", "Rome"), ("B5", "2024"), ("C5", "6"),
    ]);
    let id = wb.sheets[0].id;
    let show = |wb: &Workbook, e: &Engine, id| -> Vec<String> {
        let s = wb.sheet(id).unwrap();
        let u = s.used().unwrap();
        (0..=u.row).map(|r| (0..=u.col).map(|c| ops::shown(wb, e, s, Pos::new(r, c))).collect::<Vec<_>>().join("|")).collect()
    };
    let range = Range::new(at("A1"), at("C5"));
    let mut o = ops::Summary { source: id, range, header: true, by: vec![0, 1], across: None, values: vec![(2, Sum), (2, Average)], size: (0, 0) };
    let new = ops::summarize(&mut wb, &e, &o).unwrap();
    assert_eq!(show(&wb, &e, new), [
        "City|Year|Sum of Sales|Average of Sales", "Oslo|2024|4|4", "Oslo total||4|4", "Rome|2024|26|13", "|2025|10|10",
        "Rome total||36|12", "Total||40|10",
    ]);
    // Changed and added rows count after an update. Cells beside it stay.
    let old = wb.clone();
    let s = wb.sheet_mut(id).unwrap();
    for (p, t) in [("C2", "11"), ("A6", "Bern"), ("B6", "2023"), ("C6", "1")] {
        ops::enter(s, at(p), t).unwrap();
    }
    ops::enter(wb.sheet_mut(new).unwrap(), at("F1"), "note").unwrap();
    e.sync(&old, &wb);
    assert_eq!(ops::update_summaries(&mut wb, &e).unwrap(), 1);
    let now = show(&wb, &e, new);
    assert_eq!((now.len(), &now[1][..], &now[6][..], &now[8][..]), (9, "Bern|2023|1|1||", "|2025|11|11||", "Total||42|8.4||"));
    assert!(now[0].ends_with("|note"));
    // Fewer rows leave nothing behind.
    o.by = vec![1];
    o.values.pop();
    ops::update_summary(&mut wb, &e, new, &o).unwrap();
    assert_eq!(show(&wb, &e, new), ["Year|Sum of Sales||||note", "2023|1||||", "2024|30||||", "2025|11||||", "Total|42||||"]);
    // Two values for every column.
    (o.across, o.values) = (Some(0), vec![(2, Sum), (2, Count)]);
    assert!(ops::update_summary(&mut wb, &e, new, &o).unwrap_err().contains("F1"));
    ops::clear(wb.sheet_mut(new).unwrap(), Range::cell(at("F1")), true, true);
    ops::update_summary(&mut wb, &e, new, &o).unwrap();
    assert_eq!(show(&wb, &e, new)[0], "Year|Bern: Sum of Sales|Bern: Count of Sales|Oslo: Sum of Sales|Oslo: Count of Sales|Rome: Sum of Sales|Rome: Count of Sales|Total: Sum of Sales|Total: Count of Sales");
    // It is saved with the file.
    let back = hexagrid::io::from_json(&hexagrid::io::to_json(&wb).unwrap()).unwrap();
    assert_eq!(back.sheet(new).unwrap().summary, wb.sheet(new).unwrap().summary);
    // It follows its table, and lets go when a column it needs is deleted.
    let shift = |axis, at, count| ops::Shift { axis, at, count };
    ops::shift_lines(&mut wb, id, shift(ops::Axis::Col, 0, 1)).unwrap();
    let o = wb.sheet(new).unwrap().summary.clone().unwrap();
    assert_eq!((o.by[0], o.across, o.range.start), (2, Some(1), at("B1")));
    ops::shift_lines(&mut wb, id, shift(ops::Axis::Col, 3, -1)).unwrap();
    assert!(wb.sheet(new).unwrap().summary.is_none());
}

#[test]
fn typed_input() {
    let p = |s: &str| {
        let (v, f) = numfmt::parse_input(s);
        format!("{}|{}", v.plain(), f.unwrap_or(""))
    };
    for (s, want) in [
        ("1,234", "1234|#,##0"), ("$5.50", "5.5|$#,##0.00"), ("-$5", "-5|$#,##0"), ("12.5%", "0.125|0.00%"), ("(3)", "-3|"),
        ("2024-02-29", "45351|yyyy-mm-dd"), ("2/29/2024", "45351|m/d/yyyy"), ("2/30/2024", "2/30/2024|"),
        ("29 Feb 2024", "45351|d-mmm-yy"), ("9:30", "0.395833333333333|h:mm"), ("9:30 pm", "0.895833333333333|h:mm AM/PM"),
        ("'007", "007|"), ("1-800-555", "1-800-555|"), ("true", "TRUE|"), ("1.2.3", "1.2.3|"), ("12,34", "12,34|"),
        ("inf", "inf|"), ("nan", "nan|"), ("1e3", "1000|0.00E+00"), ("#N/A", "#N/A|"), ("hello", "hello|"), ("Mars 5", "Mars 5|"),
    ] {
        assert_eq!(p(s), want, "{s}");
    }
}
