//! Excel number format codes, date serials and typed-input recognition.

use crate::model::{Rgb, Value};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

pub fn date_to_serial(d: NaiveDate) -> f64 {
    let n = (d - NaiveDate::from_ymd_opt(1899, 12, 30).unwrap()).num_days();
    // Excel counts a 29 February 1900 that never existed.
    (if n <= 60 { n - 1 } else { n }) as f64
}

pub fn datetime_to_serial(d: NaiveDateTime) -> f64 {
    let t = d.time();
    date_to_serial(d.date()) + (t.num_seconds_from_midnight() as f64 + t.nanosecond() as f64 / 1e9) / 86400.0
}

pub fn serial_to_date(n: f64) -> Option<NaiveDate> {
    if !(0.0..2_958_466.0).contains(&n) {
        return None;
    }
    let mut d = n.floor() as i64;
    if d < 60 {
        d += 1;
    }
    NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_signed(Duration::days(d))
}

pub fn now_serial() -> f64 {
    datetime_to_serial(chrono::Local::now().naive_local())
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

fn sci(n: f64, digits: usize) -> String {
    let s = format!("{n:.digits$e}");
    let (m, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap();
    format!("{}E{}{:02}", trim_zeros(m), if e < 0 { '-' } else { '+' }, e.abs())
}

/// Up to 15 significant digits, for editing and text conversion.
pub fn plain_number(n: f64) -> String {
    significant(n, 15, 1e20)
}

fn significant(n: f64, digits: i32, max: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    let a = n.abs();
    if a >= max || a < 1e-9 {
        return sci(n, digits.min(15) as usize - 1);
    }
    let mag = a.log10().floor() as i32;
    let dec = (digits - 1 - mag).clamp(0, 20) as usize;
    let s = format!("{n:.dec$}");
    let s = trim_zeros(&s);
    if s == "-0" { "0".into() } else { s.to_string() }
}

pub fn general(n: f64) -> String {
    let a = n.abs();
    if a != 0.0 && (a >= 1e11 || a < 1e-4) {
        // Large integers stay readable up to 11 digits, as in Excel.
        return if a >= 1e11 { sci(n, 5) } else { sci(n, 5) };
    }
    let int_digits = if a >= 1.0 { a.log10().floor() as i32 + 1 } else { 1 };
    significant(n, 10.max(int_digits), 1e11)
}

#[derive(Default, Debug, PartialEq)]
pub struct Shown {
    pub text: String,
    pub color: Option<Rgb>,
}

pub fn is_date(code: &str) -> bool {
    let mut it = code.chars();
    let mut found = false;
    while let Some(c) = it.next() {
        match c {
            '"' => {
                it.by_ref().find(|c| *c == '"');
            }
            '\\' | '_' | '*' => {
                it.next();
            }
            '[' => {
                let s: String = it.by_ref().take_while(|c| *c != ']').collect();
                found |= matches!(s.to_ascii_lowercase().as_str(), "h" | "hh" | "m" | "mm" | "s" | "ss");
            }
            'y' | 'Y' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'm' | 'M' => found = true,
            '0' | '#' | '?' if !found => return false,
            ';' => break,
            _ => {}
        }
    }
    found && !code.eq_ignore_ascii_case("general")
}

fn sections(code: &str) -> Vec<&str> {
    let mut out = vec![];
    let (mut start, mut quoted, mut skip) = (0, false, false);
    for (i, c) in code.char_indices() {
        if skip {
            skip = false;
        } else if c == '"' {
            quoted = !quoted;
        } else if !quoted && c == '\\' {
            skip = true;
        } else if !quoted && c == ';' {
            out.push(&code[start..i]);
            start = i + 1;
        }
    }
    out.push(&code[start..]);
    out
}

fn color_name(s: &str) -> Option<Rgb> {
    Some(match s.to_ascii_lowercase().as_str() {
        "red" => [200, 30, 30],
        "blue" => [30, 80, 200],
        "green" => [20, 130, 60],
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "yellow" => [200, 160, 0],
        "magenta" => [190, 40, 170],
        "cyan" => [0, 140, 160],
        _ => return None,
    })
}

pub fn format(v: &Value, code: &str) -> Shown {
    let n = match v {
        Value::Num(n) => *n,
        Value::Text(t) => {
            let s = sections(code);
            let sec = if s.len() >= 4 { s[3] } else if s.len() == 1 && s[0].contains('@') { s[0] } else { "@" };
            let mut out = Shown::default();
            for p in pieces(sec, &mut out.color) {
                match p {
                    Piece::Lit(l) => out.text.push_str(&l),
                    Piece::Ch('@') => out.text.push_str(t),
                    Piece::Ch(c) => out.text.push(c),
                    Piece::Elapsed(_) => {}
                }
            }
            return out;
        }
        v => return Shown { text: v.plain(), color: None },
    };
    if code.is_empty() || code.eq_ignore_ascii_case("general") || code == "@" {
        return Shown { text: general(n), color: None };
    }
    let secs = sections(code);
    let (sec, n) = pick(&secs, n);
    let mut color = None;
    let ps = pieces(sec, &mut color);
    if sec.to_ascii_lowercase().contains("general") {
        let mut t = String::new();
        let low = sec.to_ascii_lowercase();
        let at = low.find("general").unwrap();
        for p in pieces(&sec[..at], &mut color) {
            push_literal(&mut t, p);
        }
        t.push_str(&general(n));
        for p in pieces(&sec[at + 7..], &mut color) {
            push_literal(&mut t, p);
        }
        return Shown { text: t, color };
    }
    let text = if is_date(sec) { fmt_date(n, &ps) } else { fmt_number(n, &ps) };
    Shown { text, color }
}

fn push_literal(t: &mut String, p: Piece) {
    match p {
        Piece::Lit(l) => t.push_str(&l),
        Piece::Ch(c) => t.push(c),
        _ => {}
    }
}

/// Chooses the section and the number to show with it.
fn pick<'a>(secs: &[&'a str], n: f64) -> (&'a str, f64) {
    let cond = |s: &str| -> Option<bool> {
        let s = s.trim_start_matches(|c| c != '[');
        for part in s.split('[').skip(1) {
            let body = part.split(']').next()?;
            for (op, f) in [
                (">=", (|a, b| a >= b) as fn(f64, f64) -> bool),
                ("<=", |a, b| a <= b),
                ("<>", |a, b| a != b),
                (">", |a, b| a > b),
                ("<", |a, b| a < b),
                ("=", |a, b| a == b),
            ] {
                if let Some(x) = body.strip_prefix(op).and_then(|x| x.trim().parse::<f64>().ok()) {
                    return Some(f(n, x));
                }
            }
        }
        None
    };
    let num = &secs[..secs.len().min(3)];
    if num.iter().any(|s| cond(s).is_some()) {
        for s in num {
            if cond(s).unwrap_or(true) {
                return (s, n);
            }
        }
        return (num[num.len() - 1], n);
    }
    match num.len() {
        1 => (num[0], n),
        2 if n < 0.0 => (num[1], -n),
        3 if n < 0.0 => (num[1], -n),
        3 if n == 0.0 => (num[2], n),
        _ => (num[0], n),
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Lit(String),
    Ch(char),
    Elapsed(char),
}

fn pieces(sec: &str, color: &mut Option<Rgb>) -> Vec<Piece> {
    let mut out = vec![];
    let mut it = sec.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => out.push(Piece::Lit(it.by_ref().take_while(|c| *c != '"').collect())),
            '\\' => out.extend(it.next().map(|c| Piece::Lit(c.into()))),
            '_' => {
                it.next();
                out.push(Piece::Lit(" ".into()));
            }
            '*' => {
                it.next();
            }
            '[' => {
                let s: String = it.by_ref().take_while(|c| *c != ']').collect();
                let low = s.to_ascii_lowercase();
                if let Some(c) = color_name(&s) {
                    *color = Some(c);
                } else if let Some(cur) = s.strip_prefix('$') {
                    out.push(Piece::Lit(cur.split('-').next().unwrap_or("").into()));
                } else if !low.is_empty() && low.chars().all(|c| "hms".contains(c)) {
                    out.push(Piece::Elapsed(low.chars().next().unwrap()));
                }
            }
            c => out.push(Piece::Ch(c)),
        }
    }
    out
}

/// Rounds halves away from zero on the decimal text, as Excel displays them.
pub fn fixed(n: f64, dec: usize) -> String {
    let p = 10f64.powi(dec.min(15) as i32);
    let scaled = n.abs() * p;
    if scaled < 1e15 {
        // Nudge values such as 1.005 that sit just under the half.
        let r = (scaled * (1.0 + 4.0 * f64::EPSILON) + 0.5).floor() / p;
        format!("{r:.dec$}")
    } else {
        format!("{:.dec$}", n.abs())
    }
}

fn group(int: &str) -> String {
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn fmt_number(n: f64, ps: &[Piece]) -> String {
    let is_digit = |p: &Piece| matches!(p, Piece::Ch('0' | '#' | '?'));
    let Some(first) = ps.iter().position(is_digit) else {
        // Only literals, e.g. "-" in an accounting format.
        let mut t = String::new();
        ps.iter().cloned().for_each(|p| push_literal(&mut t, p));
        return t;
    };
    let last = ps.iter().rposition(is_digit).unwrap();
    let mut n = n;
    for p in ps {
        if *p == Piece::Ch('%') {
            n *= 100.0;
        }
    }
    // Commas directly after the last digit divide by 1000.
    let mut tail = last + 1;
    while ps.get(tail) == Some(&Piece::Ch(',')) {
        n /= 1000.0;
        tail += 1;
    }
    let body = &ps[first..=last];
    let slash = body.iter().position(|p| *p == Piece::Ch('/'));
    let exp = body.iter().position(|p| matches!(p, Piece::Ch('E' | 'e')));
    let mut neg = n < 0.0;
    let core = if let Some(s) = slash {
        fmt_fraction(n.abs(), body, s)
    } else {
        let mant = &body[..exp.unwrap_or(body.len())];
        let dot = mant.iter().position(|p| *p == Piece::Ch('.'));
        let (ip, dp) = match dot {
            Some(d) => (&mant[..d], &mant[d + 1..]),
            None => (mant, &mant[..0]),
        };
        let dec = dp.iter().filter(|p| is_digit(p)).count();
        let min_dec = dp.iter().rposition(|p| *p == Piece::Ch('0')).map_or(0, |i| dp[..=i].iter().filter(|p| is_digit(p)).count());
        let (val, e10) = if exp.is_some() && n != 0.0 {
            let mut e = n.abs().log10().floor() as i32;
            let mut m = n.abs() / 10f64.powi(e);
            if fixed(m, dec).starts_with("10") {
                e += 1;
                m /= 10.0;
            }
            (m, e)
        } else {
            (n.abs(), 0)
        };
        let s = fixed(val, dec);
        let (i, d) = s.split_once('.').unwrap_or((&s, ""));
        if s.bytes().all(|b| b == b'0' || b == b'.') {
            neg = false;
        }
        let has_comma = ip.iter().any(|p| *p == Piece::Ch(','));
        let zeros = ip.iter().filter(|p| **p == Piece::Ch('0')).count();
        let has_lit = ip.iter().any(|p| !matches!(p, Piece::Ch('0' | '#' | '?' | ',')));
        let mut int = if i == "0" && zeros == 0 { String::new() } else { i.to_string() };
        while int.len() < zeros {
            int.insert(0, '0');
        }
        let mut out = String::new();
        if has_lit {
            // Literals inside the integer part, e.g. 000-00-0000.
            let slots = ip.iter().filter(|p| is_digit(p)).count();
            let digits: Vec<char> = int.chars().collect();
            let extra = digits.len().saturating_sub(slots);
            out.extend(&digits[..extra]);
            let mut k = 0;
            for p in ip {
                if is_digit(p) {
                    let idx = (k + digits.len()).checked_sub(slots);
                    if let Some(c) = idx.and_then(|x| digits.get(x)) {
                        out.push(*c);
                    }
                    k += 1;
                } else {
                    push_literal(&mut out, p.clone());
                }
            }
        } else {
            out = if has_comma { group(&int) } else { int };
        }
        let mut d = d.to_string();
        while d.len() > min_dec && d.ends_with('0') {
            d.pop();
        }
        if dot.is_some() {
            out.push('.');
            out.push_str(&d);
        }
        if let Some(x) = exp {
            let width = body[x..].iter().filter(|p| is_digit(p)).count();
            let plus = body.get(x + 1) == Some(&Piece::Ch('+'));
            out.push('E');
            if e10 < 0 {
                out.push('-');
            } else if plus {
                out.push('+');
            }
            out.push_str(&format!("{:0width$}", e10.abs()));
        }
        out
    };
    let mut t = String::new();
    if neg {
        t.push('-');
    }
    ps[..first].iter().filter(|p| **p != Piece::Ch(',')).cloned().for_each(|p| push_literal(&mut t, p));
    t.push_str(&core);
    ps[tail..].iter().cloned().for_each(|p| push_literal(&mut t, p));
    t
}

fn fmt_fraction(n: f64, body: &[Piece], slash: usize) -> String {
    let den: String =
        body[slash + 1..].iter().map_while(|p| if let Piece::Ch(c) = p { Some(*c) } else { None }).collect();
    let whole_part = body[..slash].iter().any(|p| matches!(p, Piece::Ch(' ') | Piece::Lit(_)));
    let whole = if whole_part { n.floor() } else { 0.0 };
    let frac = n - whole;
    let (num, d) = match den.trim().parse::<u32>() {
        Ok(d) if d > 0 => ((frac * d as f64).round() as u32, d),
        _ => {
            let max = 10u32.pow(den.trim().len().clamp(1, 4) as u32) - 1;
            // The first denominator that is clearly closer wins, so fractions stay reduced.
            let mut best = (0, 1, f64::MAX);
            for d in 1..=max {
                let k = (frac * d as f64).round();
                let err = (frac - k / d as f64).abs();
                if err < best.2 - 1e-12 {
                    best = (k as u32, d, err);
                }
            }
            (best.0, best.1)
        }
    };
    if num == 0 && whole_part {
        format!("{whole}")
    } else if num == d && whole_part {
        format!("{}", whole + 1.0)
    } else if whole > 0.0 {
        format!("{whole} {num}/{d}")
    } else {
        format!("{num}/{d}")
    }
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn fmt_date(n: f64, ps: &[Piece]) -> String {
    // Fraction digits after seconds decide the rounding.
    let frac_digits = ps
        .windows(2)
        .position(|w| w[0] == Piece::Ch('.') && w[1] == Piece::Ch('0'))
        .map_or(0, |i| ps[i + 1..].iter().take_while(|p| **p == Piece::Ch('0')).count().min(3));
    let unit = 10f64.powi(frac_digits as i32);
    let ticks = (n * 86400.0 * unit).round();
    let total = (ticks / unit).floor();
    let sub = ticks - total * unit;
    let Some(date) = serial_to_date((total / 86400.0).floor()) else {
        return "########".into();
    };
    let sod = total.rem_euclid(86400.0) as u32;
    let (h, m, s) = (sod / 3600, sod / 60 % 60, sod % 60);
    let lower = |p: &Piece| match p {
        Piece::Ch(c) => c.to_ascii_lowercase(),
        Piece::Elapsed(c) => *c,
        _ => '\0',
    };
    let txt: String = ps.iter().map(lower).collect::<Vec<_>>().iter().collect();
    let ampm = txt.contains("am/pm") || txt.contains("a/p");
    let mut out = String::new();
    let mut i = 0;
    let mut prev = '\0';
    while i < ps.len() {
        let c = lower(&ps[i]);
        if let Piece::Elapsed(c) = ps[i] {
            out.push_str(&match c {
                'h' => format!("{}", (total / 3600.0).floor()),
                'm' => format!("{}", (total / 60.0).floor()),
                _ => format!("{total}"),
            });
            prev = c;
            i += 1;
            continue;
        }
        let mut k = i;
        while k < ps.len() && matches!(ps[k], Piece::Ch(_)) && lower(&ps[k]) == c {
            k += 1;
        }
        let w = k - i;
        match c {
            'y' => out.push_str(&if w <= 2 {
                format!("{:02}", date.year() % 100)
            } else {
                format!("{:04}", date.year())
            }),
            'm' => {
                let next = ps[k..].iter().map(lower).find(|c| "ymdhs".contains(*c));
                if prev == 'h' || next == Some('s') {
                    out.push_str(&if w == 1 { format!("{m}") } else { format!("{m:02}") });
                } else {
                    let name = MONTHS[date.month0() as usize];
                    out.push_str(&match w {
                        1 => format!("{}", date.month()),
                        2 => format!("{:02}", date.month()),
                        3 => name[..3].into(),
                        5 => name[..1].into(),
                        _ => name.to_string(),
                    });
                }
            }
            'd' => {
                let name = DAYS[date.weekday().num_days_from_monday() as usize];
                out.push_str(&match w {
                    1 => format!("{}", date.day()),
                    2 => format!("{:02}", date.day()),
                    3 => name[..3].into(),
                    _ => name.to_string(),
                });
            }
            'h' => {
                let h = if ampm { (h + 11) % 12 + 1 } else { h };
                out.push_str(&if w == 1 { format!("{h}") } else { format!("{h:02}") });
            }
            's' => out.push_str(&if w == 1 { format!("{s}") } else { format!("{s:02}") }),
            'a' if ampm => {
                let long = ps[i..].iter().map(lower).take(5).collect::<String>() == "am/pm";
                let t = if h < 12 { "AM" } else { "PM" };
                out.push_str(if long { t } else { &t[..1] });
                i += if long { 5 } else { 3 };
                continue;
            }
            '.' if frac_digits > 0 && matches!(ps.get(k), Some(Piece::Ch('0'))) => {
                out.push_str(&format!(".{:0w$}", sub as u32, w = frac_digits));
                i = k + frac_digits;
                continue;
            }
            _ => {
                push_literal(&mut out, ps[i].clone());
                i += 1;
                continue;
            }
        }
        prev = c;
        i = k;
    }
    out
}

/// Text to put in the editor for a constant.
pub fn edit_text(v: &Value, fmt: &str) -> String {
    match v {
        Value::Num(n) if is_date(fmt) && (0.0..2_958_466.0).contains(n) => {
            let has_date = *n >= 1.0;
            let has_time = n.fract() > 1e-9;
            let code = match (has_date, has_time) {
                (true, true) => "yyyy-mm-dd hh:mm:ss",
                (true, false) => "yyyy-mm-dd",
                _ => "hh:mm:ss",
            };
            format(v, code).text
        }
        Value::Num(n) if fmt.ends_with('%') => format!("{}%", plain_number(n * 100.0)),
        // Protect text that would otherwise turn into another type.
        Value::Text(t) if fmt != "@" && (t.starts_with(['=', '\'']) || !matches!(parse_input(t).0, Value::Text(_))) => {
            format!("'{t}")
        }
        v => v.plain(),
    }
}

/// Recognises numbers, currency, percentages, dates, times, booleans and errors.
/// Returns the value and a number format that suits what was typed.
pub fn parse_input(s: &str) -> (Value, Option<&'static str>) {
    if let Some(t) = s.strip_prefix('\'') {
        return (Value::text(t), None);
    }
    let t = s.trim();
    if t.is_empty() {
        return (if s.is_empty() { Value::Empty } else { Value::text(s) }, None);
    }
    if t.eq_ignore_ascii_case("true") {
        return (Value::Bool(true), None);
    }
    if t.eq_ignore_ascii_case("false") {
        return (Value::Bool(false), None);
    }
    if let Some(e) = crate::model::ErrKind::parse(t) {
        return (Value::Err(e), None);
    }
    if let Some((n, f)) = parse_number(t) {
        return (Value::Num(n), f);
    }
    if let Some((n, f)) = parse_datetime(t) {
        return (Value::Num(n), Some(f));
    }
    (Value::text(s), None)
}

/// Strict decimal syntax, optional thousands separators.
fn decimal(t: &str) -> Option<(f64, bool, bool)> {
    if !t.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
        || !t.bytes().any(|b| b.is_ascii_digit())
        || !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'+' | b'-' | b'e' | b'E'))
    {
        return None;
    }
    let grouped = t.contains(',');
    if grouped {
        let int = t.trim_start_matches(['+', '-']).split('.').next()?;
        let mut g = int.split(',');
        let head = g.next()?;
        if head.is_empty() || head.len() > 3 || !g.all(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        if t.split('.').nth(1).is_some_and(|d| d.contains(',')) {
            return None;
        }
    }
    let n: f64 = t.replace(',', "").parse().ok()?;
    n.is_finite().then_some((n, grouped, t.contains('.')))
}

fn parse_number(t: &str) -> Option<(f64, Option<&'static str>)> {
    if let Some((n, g, d)) = decimal(t) {
        let sci = t.contains(['e', 'E']);
        return Some((n, match (sci, g, d) {
            (true, ..) => Some("0.00E+00"),
            (_, true, true) => Some("#,##0.00"),
            (_, true, false) => Some("#,##0"),
            _ => None,
        }));
    }
    if let Some(p) = t.strip_suffix('%') {
        let (n, _, d) = decimal(p.trim_end())?;
        return Some((n / 100.0, Some(if d { "0.00%" } else { "0%" })));
    }
    if let Some(p) = t.strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
        let (n, f) = parse_number(p)?;
        return (n >= 0.0 && !p.starts_with(['+', '-', '('])).then_some((-n, f));
    }
    let (neg, u) = t.strip_prefix('-').map_or((false, t), |u| (true, u));
    for (sym, whole, dec) in [
        ("$", "$#,##0", "$#,##0.00"),
        ("€", "€#,##0", "€#,##0.00"),
        ("£", "£#,##0", "£#,##0.00"),
        ("¥", "¥#,##0", "¥#,##0.00"),
    ] {
        if let Some((n, _, d)) = u.strip_prefix(sym).and_then(|p| decimal(p.trim_start())) {
            return Some((if neg { -n } else { n }, Some(if d { dec } else { whole })));
        }
    }
    None
}

pub fn parse_datetime(t: &str) -> Option<(f64, &'static str)> {
    if !t.bytes().any(|b| b.is_ascii_digit()) || t.len() > 40 {
        return None;
    }
    if let Some((n, secs)) = parse_time(t) {
        return Some((n, if secs { "h:mm:ss" } else if t.contains(['m', 'M']) { "h:mm AM/PM" } else { "h:mm" }));
    }
    if let Some(r) = parse_date(t) {
        return Some(r);
    }
    // Date and time separated by a space or ISO "T".
    let cut = t.find('T').filter(|i| t[i + 1..].starts_with(|c: char| c.is_ascii_digit())).or_else(|| {
        let colon = t.find(':')?;
        t[..colon].rfind(' ')
    })?;
    let (d, _) = parse_date(t[..cut].trim())?;
    let (tm, _) = parse_time(t[cut + 1..].trim_end_matches('Z'))?;
    Some((d + tm, "yyyy-mm-dd h:mm"))
}

fn parse_time(t: &str) -> Option<(f64, bool)> {
    let low = t.to_ascii_lowercase();
    let (body, pm) = if let Some(b) = low.strip_suffix("am") {
        (b.trim_end().to_string(), Some(false))
    } else if let Some(b) = low.strip_suffix("pm") {
        (b.trim_end().to_string(), Some(true))
    } else {
        (low, None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() > 3 || (parts.len() == 1 && pm.is_none()) {
        return None;
    }
    let mut h: u32 = parts[0].parse().ok()?;
    let m: u32 = parts.get(1).map_or(Some(0), |p| p.parse().ok())?;
    let s: f64 = parts.get(2).map_or(Some(0.0), |p| p.parse().ok())?;
    if m > 59 || !(0.0..60.0).contains(&s) || parts.iter().any(|p| p.starts_with(['+', '-'])) {
        return None;
    }
    if let Some(pm) = pm {
        if h == 0 || h > 12 {
            return None;
        }
        h = h % 12 + if pm { 12 } else { 0 };
    } else if h > 9999 {
        return None;
    }
    Some(((h * 3600 + m * 60) as f64 / 86400.0 + s / 86400.0, parts.len() == 3))
}

fn parse_date(t: &str) -> Option<(f64, &'static str)> {
    let words: Vec<&str> = t.split(['/', '-', ' ', ',']).filter(|w| !w.is_empty()).collect();
    if !(2..=3).contains(&words.len()) {
        return None;
    }
    let month = |w: &str| {
        let w = w.trim_end_matches('.').to_lowercase();
        (w.len() >= 3).then(|| MONTHS.iter().position(|m| m.to_lowercase().starts_with(&w)))?.map(|i| i as u32 + 1)
    };
    let num = |w: &str| w.bytes().all(|b| b.is_ascii_digit()).then(|| w.parse::<u32>().ok())?;
    let year = |w: &str| {
        num(w).and_then(|y| match w.len() {
            4 => Some(y as i32),
            2 => Some(if y < 30 { 2000 } else { 1900 } + y as i32),
            _ => None,
        })
    };
    let this_year = chrono::Local::now().year();
    let (y, m, d, f) = if let Some(m) = month(words[0]) {
        // Mar 5 2026, March 2026, Mar 5
        match words.len() {
            3 => (year(words[2])?, m, num(words[1])?, "d-mmm-yy"),
            _ if words[1].len() == 4 => (year(words[1])?, m, 1, "mmm-yy"),
            _ => (this_year, m, num(words[1])?, "d-mmm"),
        }
    } else if let Some(m) = month(words[1]) {
        match words.len() {
            3 => (year(words[2])?, m, num(words[0])?, "d-mmm-yy"),
            _ => (this_year, m, num(words[0])?, "d-mmm"),
        }
    } else if t.contains([' ', ',']) {
        return None;
    } else if words.len() == 3 && words[0].len() == 4 {
        (year(words[0])?, num(words[1])?, num(words[2])?, "yyyy-mm-dd")
    } else if words.len() == 3 {
        (year(words[2])?, num(words[0])?, num(words[1])?, "m/d/yyyy")
    } else if t.contains('/') {
        (this_year, num(words[0])?, num(words[1])?, "d-mmm")
    } else {
        return None;
    };
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    (date.year() >= 1900).then(|| (date_to_serial(date), f))
}

pub fn time_of(n: f64) -> NaiveTime {
    let s = ((n - n.floor()) * 86400.0).round() as u32 % 86400;
    NaiveTime::from_num_seconds_from_midnight_opt(s, 0).unwrap()
}

/// Adds or removes a decimal place in every numeric section of a format.
pub fn change_decimals(code: &str, delta: i32, sample: Option<f64>) -> String {
    if code.eq_ignore_ascii_case("general") || code == "@" {
        let cur = sample.map_or(0, |n| general(n).split_once('.').map_or(0, |d| d.1.len() as i32));
        let d = (cur + delta).clamp(0, 15) as usize;
        return if d == 0 { "0".into() } else { format!("0.{}", "0".repeat(d)) };
    }
    if is_date(code) {
        return code.into();
    }
    sections(code)
        .iter()
        .map(|s| match s.find('.') {
            Some(dot) => {
                let n = s[dot + 1..].bytes().take_while(|b| matches!(b, b'0' | b'#' | b'?')).count();
                let new = (n as i32 + delta).clamp(0, 15) as usize;
                let rest = &s[dot + 1 + n..];
                let dot_s = if new == 0 { "" } else { "." };
                format!("{}{dot_s}{}{rest}", &s[..dot], "0".repeat(new))
            }
            None if delta > 0 => match s.rfind(['0', '#']) {
                Some(i) => format!("{}.0{}", &s[..=i], &s[i + 1..]),
                None => s.to_string(),
            },
            None => s.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}
