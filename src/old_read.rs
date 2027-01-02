//! Reads the workbooks of old Excel (`.xls`, `.xlsb`) and of LibreOffice (`.ods`): values, formulas and merged cells.

use crate::formula::Formula;
use crate::io::Loaded;
use crate::model::*;
use crate::ops;
use calamine::{Data, Reader, Sheets};
use std::io::Cursor;
use std::sync::Arc;

pub fn read(ext: &str, bytes: &[u8]) -> Result<Loaded, String> {
    let c = Cursor::new(bytes);
    let bad = |e: &dyn std::fmt::Display| format!("The file is damaged or protected by a password ({e}).");
    let mut book = match ext {
        "ods" => Sheets::Ods(calamine::Ods::new(c).map_err(|e| bad(&e))?),
        "xlsb" => Sheets::Xlsb(calamine::Xlsb::new(c).map_err(|e| bad(&e))?),
        _ => Sheets::Xls(calamine::Xls::new(c).map_err(|e| bad(&e))?),
    };
    let mut wb = Workbook { sheets: vec![], ..Default::default() };
    wb.next_id = 1;
    let mut lost = 0;
    for name in book.sheet_names().to_vec() {
        let Ok(cells) = book.worksheet_range(&name) else { continue };
        let mut s = Sheet::new(wb.next_id, name.clone());
        wb.next_id += 1;
        let (r0, c0) = cells.start().unwrap_or((0, 0));
        for (r, c, v) in cells.used_cells() {
            let p = Pos::new(r as u32 + r0, c as u32 + c0);
            if p.row >= MAX_ROWS || p.col >= MAX_COLS {
                continue;
            }
            let mut fmt = None;
            let v = match v {
                Data::Int(n) => Value::Num(*n as f64),
                Data::Float(n) => Value::Num(*n),
                Data::Bool(b) => Value::Bool(*b),
                Data::DateTime(d) => {
                    let n = d.as_f64();
                    fmt = Some(if d.is_duration() { "[h]:mm:ss" } else if n < 1.0 { "hh:mm" } else if n.fract() == 0.0 { "yyyy-mm-dd" } else { "yyyy-mm-dd hh:mm" });
                    Value::Num(n)
                }
                // Dates of LibreOffice are texts such as 2026-12-31.
                Data::DateTimeIso(t) => {
                    ops::enter_lenient(&mut s, p, &t.replace('T', " "));
                    continue;
                }
                Data::DurationIso(t) => match duration(t) {
                    Some(n) => {
                        fmt = Some("[h]:mm:ss");
                        Value::Num(n)
                    }
                    None => Value::text(t),
                },
                Data::Error(e) => Value::text(e.to_string()),
                Data::Empty => continue,
                v => Value::text(v.to_string()),
            };
            s.set_content(p, Content::Value(v));
            if let Some(f) = fmt {
                s.set_style(p, Arc::new(Style { fmt: f.into(), ..Default::default() }));
            }
        }
        if let Ok(f) = book.worksheet_formula(&name) {
            let (r0, c0) = f.start().unwrap_or((0, 0));
            for (r, c, t) in f.used_cells().filter(|f| !f.2.is_empty()) {
                let p = Pos::new(r as u32 + r0, c as u32 + c0);
                let t = if ext == "ods" { open_formula(t) } else { t.trim_start_matches('=').to_string() };
                match Formula::new(&t) {
                    Ok(f) if p.row < MAX_ROWS && p.col < MAX_COLS => s.set_content(p, Content::Formula(Arc::new(f))),
                    // Its last result stays.
                    _ => lost += 1,
                }
            }
        }
        wb.sheets.push(s);
    }
    let mut warnings = vec!["Colours, borders, charts and pictures: only values and formulas were read".to_string()];
    if lost > 0 {
        warnings.push(format!("{lost} formulas that HexaGrid does not know: their results were kept"));
    }
    Ok(Loaded { wb, warnings, separator: None })
}
/// "PT36H05M00S" in days.
fn duration(t: &str) -> Option<f64> {
    let (mut sum, mut n) = (0.0, String::new());
    for c in t.strip_prefix("PT")?.chars() {
        match c {
            'H' | 'M' | 'S' => sum += std::mem::take(&mut n).replace(',', ".").parse::<f64>().ok()? * match c { 'H' => 3600.0, 'M' => 60.0, _ => 1.0 },
            c => n.push(c),
        }
    }
    Some(sum / 86400.0)
}
/// `of:=SUM([.A1:.B2];[$Other.C3])` as `SUM(A1:B2,Other!C3)`.
fn open_formula(t: &str) -> String {
    let t = t.trim_start_matches("of:").trim_start_matches("oooc:").trim_start_matches('=');
    let (mut out, mut chars, mut text) = (String::new(), t.chars(), false);
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                text = !text;
                out.push(c);
            }
            _ if text => out.push(c),
            ';' => out.push(','),
            '[' => {
                // A name of a sheet can have a bracket only inside of quotes.
                let (mut inside, mut quoted) = (String::new(), false);
                for c in chars.by_ref() {
                    quoted ^= c == '\'';
                    if c == ']' && !quoted {
                        break;
                    }
                    inside.push(c);
                }
                let mut ends = vec![String::new()];
                let mut quoted = false;
                for c in inside.chars() {
                    quoted ^= c == '\'';
                    if c == ':' && !quoted { ends.push(String::new()) } else { ends.last_mut().unwrap().push(c) }
                }
                for (i, e) in ends.iter().enumerate() {
                    if i > 0 {
                        out.push(':');
                    }
                    match e.rsplit_once('.') {
                        Some((sheet, cell)) => {
                            let sheet = sheet.trim_start_matches('$');
                            if !sheet.is_empty() && i == 0 {
                                out += sheet;
                                out.push('!');
                            }
                            out += cell;
                        }
                        None => out += e,
                    }
                }
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use std::io::Write;

    #[test]
    fn formulas_of_libreoffice() {
        for (a, b) in [("of:=SUM([.A1:.B2];[$Other.C$3])", "SUM(A1:B2,Other!C$3)"), ("of:=IF([.A1]>1;\"a;[b\";['My sheet'.A1])", "IF(A1>1,\"a;[b\",'My sheet'!A1)"), ("of:=[$Two.A1:.B2]", "Two!A1:B2")] {
            assert_eq!(open_formula(a), b);
        }
        assert_eq!(duration("PT36H30M00S"), Some(36.5 / 24.0));
    }
    #[test]
    fn open_document() {
        let content = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:spreadsheet><table:table table:name="First"><table:table-row><table:table-cell office:value-type="float" office:value="2"><text:p>2</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>word</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell office:value-type="float" office:value="4" table:formula="of:=[.A1]*2"><text:p>4</text:p></table:table-cell><table:table-cell office:value-type="date" office:date-value="2026-12-31"><text:p>x</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#;
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        for (n, t) in [("mimetype", "application/vnd.oasis.opendocument.spreadsheet"), ("META-INF/manifest.xml", r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"/>"#), ("content.xml", content)] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(t.as_bytes()).unwrap();
        }
        let l = crate::io::read(std::path::Path::new("a.ods"), &z.finish().unwrap().into_inner()).unwrap();
        let e = Engine::new(&l.wb);
        let s = &l.wb.sheets[0];
        let at = |r, c| e.value_in(&l.wb, s, Pos::new(r, c));
        assert_eq!((s.name.as_str(), at(0, 0), at(1, 0), at(0, 1)), ("First", Value::Num(2.0), Value::Num(4.0), Value::text("word")));
        assert!(matches!(s.content(Pos::new(1, 0)), Content::Formula(_)) && matches!(at(1, 1), Value::Num(n) if n > 46000.0));
        for e in ["ods", "xls", "xlsb"] {
            assert!(read(e, b"nonsense").is_err());
        }
    }
    #[test]
    fn records() {
        let l = crate::io::read(std::path::Path::new("a.json"), br#"[{"name":"Ann","n":1.5},{"name":"Bo","ok":true,"more":{"x":1}}]"#).unwrap();
        let s = &l.wb.sheets[0];
        let at = |r, c| s.content(Pos::new(r, c)).clone();
        assert_eq!((at(0, 0), at(0, 2), at(1, 1), at(2, 2)), (Content::Value(Value::text("name")), Content::Value(Value::text("ok")), Content::Value(Value::Num(1.5)), Content::Value(Value::Bool(true))));
        assert_eq!(at(2, 3), Content::Value(Value::text("{\"x\":1}")));
        assert!(crate::io::read(std::path::Path::new("a.json"), b"{").is_err());
    }
    /// `HEXA_REAL`: a folder with `a.ods` and `a.xls` that another program made.
    #[test]
    #[ignore]
    fn real_files() {
        let dir = std::path::PathBuf::from(std::env::var("HEXA_REAL").unwrap());
        for e in ["ods", "xls"] {
            let l = crate::io::load(&dir.join(format!("a.{e}"))).unwrap();
            println!("== {e} {:?}", l.warnings);
            for s in &l.wb.sheets {
                let list: Vec<String> = s.cells.iter().take(14).map(|(p, c)| format!("{},{}: {:?}", p.row, p.col, c.content).chars().take(70).collect()).collect();
                println!("{} ({} cells) {list:#?}", s.name, s.cells.len());
            }
        }
    }
}
