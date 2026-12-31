//! Finished sheets to start with: only cells, formulas and looks, like anything a user makes.

use crate::model::*;
use crate::ops;

pub const ALL: [(&str, fn() -> Workbook); 4] = [("Budget", budget), ("Invoice", invoice), ("Grades", grades), ("Year calendar", calendar)];

const HEAD: Rgb = [0x1f, 0x6f, 0x5c];
const SOFT: Rgb = [0xe3, 0xf1, 0xed];
const MONEY: &str = "#,##0.00";

struct Page(Sheet);
impl Page {
    fn put(&mut self, at: &str, rows: &[&[&str]]) {
        let p = range(at).start;
        for (r, row) in rows.iter().enumerate() {
            for (c, t) in row.iter().enumerate().filter(|x| !x.1.is_empty()) {
                ops::enter(&mut self.0, Pos::new(p.row + r as u32, p.col + c as u32), t).expect("templates are right");
            }
        }
    }
    fn look(&mut self, at: &str, f: impl Fn(&mut Style)) {
        ops::restyle(&mut self.0, range(at), |_, s| f(s));
    }
    fn title(&mut self, at: &str) {
        self.look(at, |s| (s.bold, s.size) = (true, 200));
        self.0.row_h.insert(0, 38.0);
    }
    fn head(&mut self, at: &str) {
        self.look(at, |s| (s.bold, s.fill, s.color) = (true, Some(HEAD), Some([255; 3])));
    }
    fn sum(&mut self, at: &str) {
        self.look(at, |s| (s.bold, s.fill, s.color) = (true, Some(SOFT), Some([20, 30, 28])));
    }
    fn wide(&mut self, w: &[f32]) {
        w.iter().enumerate().for_each(|(i, w)| _ = self.0.col_w.insert(i as u32, *w));
    }
    fn book(self) -> Workbook {
        let mut wb = Workbook::default();
        let mut s = self.0;
        s.id = wb.sheets[0].id;
        let id = s.id;
        *wb.sheet_mut(id).unwrap() = s;
        wb
    }
}
fn page(name: &str) -> Page {
    Page(Sheet::new(Workbook::default().sheets[0].id, name))
}
fn range(t: &str) -> Range {
    let cell = |t: &str| crate::formula::parse_cell(t).map(|c| Pos::new(c.row, c.col)).expect("a cell");
    let (a, b) = t.split_once(':').unwrap_or((t, t));
    Range::new(cell(a), cell(b))
}

fn budget() -> Workbook {
    let mut p = page("Budget");
    p.put("A1", &[&["Budget for a month"]]);
    p.put("A3", &[&["Income", "Planned", "Real", "Difference"], &["Salary", "2500", "2500"], &["Other", "100", "0"], &["Total income"]]);
    p.put("A8", &[&["Spending", "Planned", "Real", "Difference"], &["Home", "900", "900"], &["Food", "400", "0"], &["Getting around", "120", "0"], &["Phone and internet", "60", "60"], &["Insurance", "110", "110"], &["Clothes", "80", "0"], &["Free time", "150", "0"], &["Savings", "300", "300"], &["Other", "100", "0"], &["Total spending"]]);
    p.put("A20", &[&["Left over", "=B6-B18", "=C6-C18"]]);
    for r in [4, 5, 6] {
        p.put(&format!("D{r}"), &[&[&format!("=C{r}-B{r}")]]);
    }
    // Spending less than planned is good, so it is the other way round.
    for r in 9..=18 {
        p.put(&format!("D{r}"), &[&[&format!("=B{r}-C{r}")]]);
    }
    p.put("B6", &[&["=SUM(B4:B5)", "=SUM(C4:C5)"]]);
    p.put("B18", &[&["=SUM(B9:B17)", "=SUM(C9:C17)"]]);
    p.look("B4:D20", |s| s.fmt = MONEY.into());
    p.title("A1");
    ["A3:D3", "A8:D8"].iter().for_each(|r| p.head(r));
    ["A6:D6", "A18:D18", "A20:D20"].iter().for_each(|r| p.sum(r));
    ["B3:D3", "B8:D8"].iter().for_each(|r| p.look(r, |s| s.h = HAlign::Right));
    p.wide(&[190.0, 110.0, 110.0, 110.0]);
    p.0.cond.push(CondFmt { range: range("D4:D20"), rule: Rule::Less(0.0), fill: None, color: Some([200, 40, 40]), bold: false });
    p.book()
}

fn invoice() -> Workbook {
    let mut p = page("Invoice");
    p.put("A1", &[&["INVOICE"], &[], &["From"], &["Your name"], &["Your street"], &["Your town"]]);
    p.put("C3", &[&["Number", "1"], &["Date", "=TODAY()"], &["Pay before", "=D4+30"]]);
    p.put("A8", &[&["To"], &["Name of the customer"], &["Street"], &["Town"]]);
    p.put("A13", &[&["What", "How many", "Price", "Total"], &["First thing", "2", "50"], &["Second thing", "1", "120"]]);
    for r in 14..=23 {
        p.put(&format!("D{r}"), &[&[&format!("=IF(B{r}=\"\",\"\",B{r}*C{r})")]]);
    }
    p.put("C25", &[&["Together", "=SUM(D14:D23)"], &["Tax", "20%"], &["To pay", "=D25*(1+D26)"]]);
    p.put("A29", &[&["Thank you! Please pay to: your bank account"]]);
    p.title("A1");
    p.head("A13:D13");
    p.look("B13:D13", |s| s.h = HAlign::Right);
    p.look("C14:D25", |s| s.fmt = MONEY.into());
    p.look("D27", |s| s.fmt = MONEY.into());
    p.sum("C27:D27");
    ["A3", "A8", "C3:C5", "C25:C26"].iter().for_each(|r| p.look(r, |s| s.bold = true));
    p.look("D4:D5", |s| s.fmt = "yyyy-mm-dd".into());
    p.wide(&[260.0, 90.0, 110.0, 120.0]);
    p.0.gridlines = false;
    p.book()
}

fn grades() -> Workbook {
    let mut p = page("Grades");
    p.put("A1", &[&["Grades"]]);
    p.put("A3", &[&["Name", "Test 1", "Test 2", "Homework", "Final test", "Average", "Result"], &["How much it counts", "20%", "20%", "20%", "40%"]]);
    for (i, n) in ["Alex", "Bo", "Charlie", "Dana", "Eli", "Finn"].iter().enumerate() {
        let r = i + 5;
        let marks = [[82, 75, 90, 88], [64, 58, 70, 61], [91, 95, 88, 97], [45, 52, 60, 48], [73, 80, 77, 69], [88, 84, 92, 90]][i].map(|m| m.to_string());
        p.put(&format!("A{r}"), &[&[n, &marks[0], &marks[1], &marks[2], &marks[3], &format!("=SUMPRODUCT(B{r}:E{r},$B$4:$E$4)/SUM($B$4:$E$4)"), &format!("=IF(F{r}>=90,\"A\",IF(F{r}>=80,\"B\",IF(F{r}>=70,\"C\",IF(F{r}>=60,\"D\",\"F\"))))")]]);
    }
    p.put("A12", &[&["Average", "=AVERAGE(B5:B10)", "=AVERAGE(C5:C10)", "=AVERAGE(D5:D10)", "=AVERAGE(E5:E10)", "=AVERAGE(F5:F10)"], &["Best", "=MAX(B5:B10)", "=MAX(C5:C10)", "=MAX(D5:D10)", "=MAX(E5:E10)", "=MAX(F5:F10)"]]);
    p.title("A1");
    p.head("A3:G3");
    p.sum("A12:G13");
    p.look("A4:G4", |s| s.italic = true);
    p.look("F5:F13", |s| s.fmt = "0.0".into());
    p.look("B12:E13", |s| s.fmt = "0.0".into());
    p.look("G5:G10", |s| (s.bold, s.h) = (true, HAlign::Center));
    p.wide(&[160.0, 80.0, 80.0, 90.0, 90.0, 80.0, 70.0]);
    p.0.freeze = (4, 1);
    p.book()
}

fn calendar() -> Workbook {
    let mut p = page("Calendar");
    p.put("A1", &[&["=YEAR(TODAY())", "Type another year into the first cell"]]);
    p.put("A3", &[&["Day"]]);
    for m in 1..=12u32 {
        let col = col_name(m);
        p.put(&format!("{col}3"), &[&[&format!("=DATE($A$1,{m},1)")]]);
        for d in 1..=31 {
            // Days that a month does not have stay empty.
            p.put(&format!("{col}{}", d + 3), &[&[&format!("=IF(MONTH(DATE($A$1,{m},{d}))={m},TEXT(DATE($A$1,{m},{d}),\"ddd\"),\"\")")]]);
        }
    }
    for d in 1..=31 {
        p.put(&format!("A{}", d + 3), &[&[&d.to_string()]]);
    }
    p.title("A1");
    p.look("A1", |s| s.h = HAlign::Left);
    p.look("B1", |s| s.italic = true);
    p.head("A3:M3");
    p.look("B3:M3", |s| s.fmt = "mmm".into());
    p.look("A3:M34", |s| s.h = HAlign::Center);
    p.wide(&[70.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0, 62.0]);
    for day in ["Sat", "Sun"] {
        p.0.cond.push(CondFmt { range: range("B4:M34"), rule: Rule::Equal(day.into()), fill: Some(SOFT), color: Some([20, 30, 28]), bold: false });
    }
    p.0.freeze = (3, 1);
    p.book()
}
