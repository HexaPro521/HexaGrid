//! Functions that work on single values. The caller applies them to arrays.

use crate::engine::{finite, num, text, truth};
use crate::functions::{lower, wildcard};
use crate::model::{ErrKind, Pos, Value};
use crate::numfmt;
use chrono::{Datelike, Duration, Months, NaiveDate, Timelike};
use std::cell::Cell;

type R = Result<Value, ErrKind>;

/// Uniform random number in [0, 1).
pub fn random() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    use std::hash::{BuildHasher, Hasher};
    // Browsers' programs have no random source of their own.
    #[cfg(target_arch = "wasm32")]
    let seed = || (js_sys::Math::random() * 2f64.powi(53)) as u64;
    #[cfg(not(target_arch = "wasm32"))]
    let seed = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    thread_local!(static S: Cell<u64> = const { Cell::new(0) });
    S.with(|s| {
        // xorshift64*
        let mut x = if s.get() == 0 { seed() | 1 } else { s.get() };
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        s.set(x);
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    })
}

fn round_to(x: f64, d: f64, f: impl Fn(f64) -> f64) -> f64 {
    let p = 10f64.powi(d.trunc().clamp(-300.0, 300.0) as i32);
    let y = x.abs() * p;
    if !y.is_finite() || y > 1e15 {
        return x;
    }
    // Snap away binary noise so 1.005 rounds like the decimal number.
    let half = (y * 2.0).round() / 2.0;
    let y = if (y - half).abs() < y * 1e-14 { half } else { y };
    let r = x.signum() * f(y) / p;
    if r == 0.0 { 0.0 } else { r }
}

fn half_up(y: f64) -> f64 {
    (y + 0.5).floor()
}

fn date(v: f64) -> Result<NaiveDate, ErrKind> {
    numfmt::serial_to_date(v).ok_or(ErrKind::Num)
}

/// Normal CDF by West's (2005) double-precision algorithm.
fn norm_cdf(z: f64) -> f64 {
    let x = z.abs();
    let c = if x > 37.0 {
        0.0
    } else {
        let e = (-x * x / 2.0).exp();
        if x < 7.07106781186547 {
            let a = [
                3.52624965998911e-02, 0.700383064443688, 6.37396220353165, 33.912866078383, 112.079291497871,
                221.213596169931, 220.206867912376,
            ];
            let b = [
                8.83883476483184e-02, 1.75566716318264, 16.064177579207, 86.7807322029461, 296.564248779674,
                637.333633378831, 793.826512519948, 440.413735824752,
            ];
            e * a.iter().fold(0.0, |s, k| s * x + k) / b.iter().fold(0.0, |s, k| s * x + k)
        } else {
            let f = x + 1.0 / (x + 2.0 / (x + 3.0 / (x + 4.0 / (x + 0.65))));
            e / f / 2.506628274631
        }
    };
    if z > 0.0 { 1.0 - c } else { c }
}

fn norm_inv(p: f64) -> Result<f64, ErrKind> {
    if p <= 0.0 || p >= 1.0 {
        return Err(ErrKind::Num);
    }
    let (mut a, mut b) = (-40.0, 40.0);
    for _ in 0..80 {
        let m = (a + b) / 2.0;
        if norm_cdf(m) < p { a = m } else { b = m }
    }
    Ok((a + b) / 2.0)
}

fn fv(rate: f64, n: f64, pmt: f64, pv: f64, ty: f64) -> f64 {
    if rate == 0.0 {
        return -(pv + pmt * n);
    }
    let p = (1.0 + rate).powf(n);
    -(pv * p + pmt * (1.0 + rate * ty) * (p - 1.0) / rate)
}

fn pmt(rate: f64, n: f64, pv: f64, f: f64, ty: f64) -> f64 {
    if rate == 0.0 {
        return -(pv + f) / n;
    }
    let p = (1.0 + rate).powf(n);
    -(pv * p + f) * rate / ((1.0 + rate * ty) * (p - 1.0))
}

fn ipmt(rate: f64, per: f64, n: f64, pv: f64, f: f64, ty: f64) -> f64 {
    if ty != 0.0 && per == 1.0 {
        return 0.0;
    }
    let i = fv(rate, per - 1.0, pmt(rate, n, pv, f, ty), pv, ty) * rate;
    if ty != 0.0 { i / (1.0 + rate) } else { i }
}

fn nth_split<'a>(t: &'a str, d: &str, inst: f64, after: bool) -> Option<&'a str> {
    if d.is_empty() || inst == 0.0 {
        return None;
    }
    let hits: Vec<usize> = t.match_indices(d).map(|m| m.0).collect();
    let i = if inst > 0.0 { inst as usize - 1 } else { hits.len().checked_sub(-inst as usize)? };
    let at = *hits.get(i)?;
    Some(if after { &t[at + d.len()..] } else { &t[..at] })
}

pub fn call(name: &str, v: &[Value]) -> R {
    let n = |i: usize| num(&v[i]);
    let on = |i: usize, d: f64| match v.get(i) {
        None => Ok(d),
        Some(Value::Empty) => Ok(0.0),
        Some(x) => num(x),
    };
    let t = |i: usize| text(&v[i]);
    let ok = finite;
    let b = |x: bool| Ok(Value::Bool(x));
    let s = |x: String| Ok(Value::text(x));
    let count = |i: usize, d: f64| -> Result<usize, ErrKind> {
        let k = on(i, d)?;
        if k < 0.0 { Err(ErrKind::Value) } else { Ok(k.min(1e9) as usize) }
    };
    let int = |i: usize| -> Result<i64, ErrKind> {
        let k = n(i)?.trunc();
        if k.abs() > 9e15 { Err(ErrKind::Num) } else { Ok(k as i64) }
    };
    let positive = |x: f64| if x < 0.0 { Err(ErrKind::Num) } else { finite(x) };

    match name {
        "ABS" => ok(n(0)?.abs()),
        "SIGN" => ok(if n(0)? == 0.0 { 0.0 } else { n(0)?.signum() }),
        "SQRT" => ok(n(0)?.sqrt()),
        "EXP" => ok(n(0)?.exp()),
        "LN" => ok(n(0)?.ln()),
        "LOG10" => ok(n(0)?.log10()),
        "LOG" => {
            let base = on(1, 10.0)?;
            ok(if base == 10.0 { n(0)?.log10() } else { n(0)?.ln() / base.ln() })
        }
        "POWER" => ok(n(0)?.powf(n(1)?)),
        "MOD" => {
            let (a, d) = (n(0)?, n(1)?);
            if d == 0.0 { Err(ErrKind::Div0) } else { ok(a - d * (a / d).floor()) }
        }
        "QUOTIENT" if n(1)? == 0.0 => Err(ErrKind::Div0),
        "QUOTIENT" => ok((n(0)? / n(1)?).trunc()),
        "INT" => ok(n(0)?.floor()),
        "TRUNC" | "ROUNDDOWN" => ok(round_to(n(0)?, on(1, 0.0)?, f64::floor)),
        "ROUND" => ok(round_to(n(0)?, n(1)?, half_up)),
        "ROUNDUP" => ok(round_to(n(0)?, n(1)?, f64::ceil)),
        "MROUND" => {
            let (a, m) = (n(0)?, n(1)?);
            if m == 0.0 {
                return ok(0.0);
            }
            if a * m < 0.0 { Err(ErrKind::Num) } else { ok((a / m + 1e-12).round() * m) }
        }
        "CEILING" | "FLOOR" | "CEILING.MATH" | "FLOOR.MATH" => {
            let a = n(0)?;
            let m = on(1, 1.0)?;
            let math = name.ends_with("MATH");
            if m == 0.0 {
                return if a == 0.0 || math || name == "CEILING" { ok(0.0) } else { Err(ErrKind::Div0) };
            }
            if !math && a > 0.0 && m < 0.0 {
                return Err(ErrKind::Num);
            }
            let m = if math { m.abs() } else { m };
            let q = a / m;
            let q = if (q - q.round()).abs() < 1e-12 * q.abs().max(1.0) { q.round() } else { q };
            ok(if name.starts_with('C') { q.ceil() } else { q.floor() } * m)
        }
        "EVEN" => ok(n(0)?.signum() * (n(0)?.abs() / 2.0).ceil() * 2.0),
        "ODD" => {
            let a = n(0)?;
            ok(if a == 0.0 { 1.0 } else { a.signum() * (((a.abs() + 1.0) / 2.0).ceil() * 2.0 - 1.0) })
        }
        "FACT" => {
            let k = n(0)?.floor();
            if !(0.0..=170.0).contains(&k) { Err(ErrKind::Num) } else { ok((1..=k as u32).map(f64::from).product()) }
        }
        "COMBIN" | "PERMUT" => {
            let (a, k) = (n(0)?.floor(), n(1)?.floor());
            if a < 0.0 || k < 0.0 || k > a || k > 1e6 {
                return Err(ErrKind::Num);
            }
            if name == "PERMUT" {
                return ok((0..k as u64).map(|i| a - i as f64).product());
            }
            let k = k.min(a - k);
            ok((1..=k as u64).fold(1.0, |r, i| r * (a - k + i as f64) / i as f64).round())
        }
        "PI" => ok(std::f64::consts::PI),
        "SIN" => ok(n(0)?.sin()),
        "COS" => ok(n(0)?.cos()),
        "TAN" => ok(n(0)?.tan()),
        "ASIN" => ok(n(0)?.asin()),
        "ACOS" => ok(n(0)?.acos()),
        "ATAN" => ok(n(0)?.atan()),
        "ATAN2" if n(0)? == 0.0 && n(1)? == 0.0 => Err(ErrKind::Div0),
        "ATAN2" => ok(n(1)?.atan2(n(0)?)),
        "SINH" => ok(n(0)?.sinh()),
        "COSH" => ok(n(0)?.cosh()),
        "TANH" => ok(n(0)?.tanh()),
        "DEGREES" => ok(n(0)?.to_degrees()),
        "RADIANS" => ok(n(0)?.to_radians()),
        "RANDBETWEEN" => {
            let (a, z) = (n(0)?.ceil(), n(1)?.floor());
            if a > z { Err(ErrKind::Num) } else { ok((a + random() * (z - a + 1.0)).floor()) }
        }
        "BITAND" => ok((int(0)? & int(1)?) as f64),
        "BITOR" => ok((int(0)? | int(1)?) as f64),
        "BITXOR" => ok((int(0)? ^ int(1)?) as f64),
        "BASE" | "DEC2BIN" | "DEC2HEX" => {
            let (radix, width) = match name {
                "BASE" => (int(1)?, count(2, 0.0)?),
                "DEC2BIN" => (2, count(1, 0.0)?),
                _ => (16, count(1, 0.0)?),
            };
            let mut k = int(0)?;
            if !(2..=36).contains(&radix) || width > 255 || (k < 0 && name == "BASE") {
                return Err(ErrKind::Num);
            }
            if k < 0 {
                // Ten-digit two's complement, as in Excel.
                let half: i64 = if radix == 2 { 1 << 9 } else { 1 << 39 };
                if k < -half {
                    return Err(ErrKind::Num);
                }
                k += 2 * half;
            }
            let mut d = vec![];
            while k > 0 || d.is_empty() {
                d.push(std::char::from_digit((k % radix) as u32, radix as u32).unwrap().to_ascii_uppercase());
                k /= radix;
            }
            while d.len() < width {
                d.push('0');
            }
            s(d.iter().rev().collect())
        }
        "DECIMAL" | "BIN2DEC" | "HEX2DEC" => {
            let radix = match name {
                "DECIMAL" => int(1)?,
                "BIN2DEC" => 2,
                _ => 16,
            };
            if !(2..=36).contains(&radix) {
                return Err(ErrKind::Num);
            }
            let txt = t(0)?;
            let k = i64::from_str_radix(txt.trim(), radix as u32).map_err(|_| ErrKind::Num)?;
            let signed = txt.trim().len() == 10 && name != "DECIMAL";
            let half: i64 = if radix == 2 { 1 << 9 } else { 1 << 39 };
            ok(if signed && k >= half { k - 2 * half } else { k } as f64)
        }
        "ROMAN" => {
            let mut k = int(0)?;
            if !(0..4000).contains(&k) {
                return Err(ErrKind::Value);
            }
            let mut o = String::new();
            for (x, r) in [
                (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
                (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
            ] {
                while k >= x {
                    o.push_str(r);
                    k -= x;
                }
            }
            s(o)
        }
        "NOT" => b(!truth(&v[0])?),
        "TRUE" => b(true),
        "FALSE" => b(false),

        // Statistics
        "STANDARDIZE" | "NORM.INV" if n(2)? <= 0.0 => Err(ErrKind::Num),
        "STANDARDIZE" => ok((n(0)? - n(1)?) / n(2)?),
        "NORM.DIST" | "NORM.S.DIST" => {
            let (z, sd, cum) = if name == "NORM.DIST" {
                ((n(0)? - n(1)?) / n(2)?, n(2)?, truth(&v[3])?)
            } else {
                (n(0)?, 1.0, truth(&v[1])?)
            };
            if sd <= 0.0 {
                return Err(ErrKind::Num);
            }
            ok(if cum { norm_cdf(z) } else { (-z * z / 2.0).exp() / (sd * (2.0 * std::f64::consts::PI).sqrt()) })
        }
        "NORM.INV" => ok(norm_inv(n(0)?)? * n(2)? + n(1)?),
        "NORM.S.INV" => ok(norm_inv(n(0)?)?),
        "CONFIDENCE.NORM" if n(1)? <= 0.0 || n(2)? < 1.0 => Err(ErrKind::Num),
        "CONFIDENCE.NORM" => ok(norm_inv(1.0 - n(0)? / 2.0)? * n(1)? / n(2)?.sqrt()),
        "BINOM.DIST" => {
            let (k, m, p, cum) = (n(0)?.floor(), n(1)?.floor(), n(2)?, truth(&v[3])?);
            if k < 0.0 || k > m || !(0.0..=1.0).contains(&p) || m > 5000.0 {
                return Err(ErrKind::Num);
            }
            let pmf = |k: f64| {
                if p == 0.0 || p == 1.0 {
                    return ((p == 0.0 && k == 0.0) || (p == 1.0 && k == m)) as u8 as f64;
                }
                let lc: f64 = (1..=k as u64).map(|i| ((m - k + i as f64) / i as f64).ln()).sum();
                (lc + k * p.ln() + (m - k) * (1.0 - p).ln()).exp()
            };
            ok(if cum { (0..=k as u64).map(|i| pmf(i as f64)).sum() } else { pmf(k) })
        }
        "POISSON.DIST" => {
            let (k, m, cum) = (n(0)?.floor(), n(1)?, truth(&v[2])?);
            if k < 0.0 || m < 0.0 || k > 1e6 {
                return Err(ErrKind::Num);
            }
            let (mut p, mut sum) = ((-m).exp(), 0.0);
            for i in 0..=k as u64 {
                if i > 0 {
                    p *= m / i as f64;
                }
                sum += p;
            }
            ok(if cum { sum } else { p })
        }
        "EXPON.DIST" => {
            let (x, l) = (n(0)?, n(1)?);
            if x < 0.0 || l <= 0.0 {
                return Err(ErrKind::Num);
            }
            ok(if truth(&v[2])? { 1.0 - (-l * x).exp() } else { l * (-l * x).exp() })
        }

        // Text
        "LEFT" => s(t(0)?.chars().take(count(1, 1.0)?).collect()),
        "RIGHT" => {
            let c: Vec<char> = t(0)?.chars().collect();
            s(c[c.len().saturating_sub(count(1, 1.0)?)..].iter().collect())
        }
        "MID" => {
            let st = count(1, 1.0)?;
            if st < 1 { Err(ErrKind::Value) } else { s(t(0)?.chars().skip(st - 1).take(count(2, 0.0)?).collect()) }
        }
        "LEN" => ok(t(0)?.chars().count() as f64),
        "UPPER" => s(t(0)?.to_uppercase()),
        "LOWER" => s(t(0)?.to_lowercase()),
        "PROPER" => {
            let mut start = true;
            let mut o = String::new();
            for c in t(0)?.chars() {
                if start { o.extend(c.to_uppercase()) } else { o.extend(c.to_lowercase()) }
                start = !c.is_alphabetic();
            }
            s(o)
        }
        "TRIM" => s(t(0)?.split(' ').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")),
        "CLEAN" => s(t(0)?.chars().filter(|c| *c as u32 >= 32).collect()),
        "SUBSTITUTE" => {
            let (txt, old, new) = (t(0)?, t(1)?, t(2)?);
            if old.is_empty() {
                return s(txt);
            }
            if v.len() < 4 {
                return s(txt.replace(&old, &new));
            }
            let k = count(3, 1.0)?;
            if k < 1 {
                return Err(ErrKind::Value);
            }
            s(match txt.match_indices(&old).nth(k - 1) {
                Some((i, _)) => format!("{}{new}{}", &txt[..i], &txt[i + old.len()..]),
                None => txt.clone(),
            })
        }
        "REPLACE" => {
            let c: Vec<char> = t(0)?.chars().collect();
            let st = count(1, 1.0)?;
            if st < 1 {
                return Err(ErrKind::Value);
            }
            let a = (st - 1).min(c.len());
            let z = (a + count(2, 0.0)?).min(c.len());
            s(c[..a].iter().copied().chain(t(3)?.chars()).chain(c[z..].iter().copied()).collect())
        }
        "FIND" | "SEARCH" => {
            let st = count(2, 1.0)?;
            let exact = name == "FIND";
            let (f, w): (Vec<char>, Vec<char>) = if exact {
                (t(0)?.chars().collect(), t(1)?.chars().collect())
            } else {
                (lower(&t(0)?), lower(&t(1)?))
            };
            if st < 1 || st > w.len() + 1 {
                return Err(ErrKind::Value);
            }
            let mut p = f.clone();
            p.push('*');
            (st - 1..=w.len())
                .find(|i| if exact { w[*i..].starts_with(&f) } else { wildcard(&p, &w[*i..]) })
                .map(|i| Value::Num(i as f64 + 1.0))
                .ok_or(ErrKind::Value)
        }
        "REPT" => {
            let (x, k) = (t(0)?, count(1, 0.0)?);
            if x.len().saturating_mul(k) > 32_767 { Err(ErrKind::Value) } else { s(x.repeat(k)) }
        }
        "EXACT" => b(t(0)? == t(1)?),
        "VALUE" => ok(n(0)?),
        "DATEVALUE" => ok(n(0)?.floor()),
        "TIMEVALUE" => ok(n(0)? - n(0)?.floor()),
        "NUMBERVALUE" => {
            let d = if v.len() > 1 { t(1)? } else { ".".into() };
            let g = if v.len() > 2 { t(2)? } else { ",".into() };
            let x = t(0)?.replace(' ', "").replace(&g, "").replace(&d, ".");
            let p = x.chars().rev().take_while(|c| *c == '%').count();
            let k: f64 = x.trim_end_matches('%').parse().map_err(|_| ErrKind::Value)?;
            ok(k / 100f64.powi(p as i32))
        }
        "TEXT" => {
            let val = match &v[0] {
                Value::Text(_) => n(0).map_or(v[0].clone(), Value::Num),
                Value::Empty => Value::Num(0.0),
                x => x.clone(),
            };
            s(numfmt::format(&val, &t(1)?).text)
        }
        "FIXED" | "DOLLAR" => {
            let d = on(1, 2.0)?;
            let x = round_to(n(0)?, d, half_up);
            let zeros = "0".repeat(d.clamp(0.0, 30.0) as usize);
            let dot = if zeros.is_empty() { "" } else { "." };
            let plain = name == "FIXED" && v.len() > 2 && truth(&v[2])?;
            let base = if plain { "0" } else { "#,##0" };
            let cur = if name == "DOLLAR" { "$" } else { "" };
            s(numfmt::format(&Value::Num(x), &format!("{cur}{base}{dot}{zeros}")).text)
        }
        "CHAR" | "UNICHAR" => {
            let k = int(0)?;
            if k < 1 || k > if name == "CHAR" { 255 } else { 0x10FFFF } {
                return Err(ErrKind::Value);
            }
            char::from_u32(k as u32).map(|c| Value::text(c.to_string())).ok_or(ErrKind::Value)
        }
        "CODE" | "UNICODE" => t(0)?.chars().next().map(|c| Value::Num(c as u32 as f64)).ok_or(ErrKind::Value),
        "T" => Ok(if matches!(v[0], Value::Text(_)) { v[0].clone() } else { Value::text("") }),
        "N" => Ok(Value::Num(if matches!(v[0], Value::Text(_)) { 0.0 } else { n(0)? })),
        "TEXTBEFORE" | "TEXTAFTER" => {
            let (x, d) = (t(0)?, t(1)?);
            nth_split(&x, &d, on(2, 1.0)?, name == "TEXTAFTER").map(Value::text).ok_or(ErrKind::NA)
        }
        "ADDRESS" => {
            let p = Pos::new(0, 0).offset(int(0)? - 1, int(1)? - 1).ok_or(ErrKind::Value)?;
            let k = match v.get(2) {
                None | Some(Value::Empty) => 1,
                Some(x) => num(x)? as i32,
            };
            let sheet = if v.len() > 4 { crate::formula::quote_sheet(&t(4)?) + "!" } else { String::new() };
            let dc = if matches!(k, 1 | 3) { "$" } else { "" };
            let dr = if matches!(k, 1 | 2) { "$" } else { "" };
            s(format!("{sheet}{dc}{}{dr}{}", crate::model::col_name(p.col), p.row + 1))
        }
        "HYPERLINK" => Ok(v[v.len() - 1].clone()),

        // Dates
        "DATE" => {
            let (mut y, m, d) = (int(0)?, int(1)?, int(2)?);
            if (0..1900).contains(&y) {
                y += 1900;
            }
            if y.abs() > 100_000 || m.abs() > 1_000_000 || d.abs() > 100_000_000 {
                return Err(ErrKind::Num);
            }
            let months = y * 12 + m - 1;
            let first = NaiveDate::from_ymd_opt(months.div_euclid(12) as i32, months.rem_euclid(12) as u32 + 1, 1)
                .ok_or(ErrKind::Num)?;
            let x = first.checked_add_signed(Duration::days(d - 1)).ok_or(ErrKind::Num)?;
            positive(numfmt::date_to_serial(x))
        }
        "TIME" => {
            let x = (n(0)?.trunc() * 3600.0 + n(1)?.trunc() * 60.0 + n(2)?.trunc()) / 86400.0;
            if x < 0.0 { Err(ErrKind::Num) } else { ok(x.fract()) }
        }
        "YEAR" => ok(date(n(0)?)?.year() as f64),
        "MONTH" => ok(date(n(0)?)?.month() as f64),
        "DAY" => ok(date(n(0)?)?.day() as f64),
        "HOUR" | "MINUTE" | "SECOND" => {
            let x = numfmt::time_of(num(&positive(n(0)?)?)?);
            ok(match name {
                "HOUR" => x.hour(),
                "MINUTE" => x.minute(),
                _ => x.second(),
            } as f64)
        }
        "WEEKDAY" => {
            let d = date(n(0)?)?.weekday().num_days_from_monday() as i64;
            let ty = on(1, 1.0)? as i64;
            ok(match ty {
                1 => (d + 1) % 7 + 1,
                2 => d + 1,
                3 => d,
                11..=17 => (d - (ty - 11)).rem_euclid(7) + 1,
                _ => return Err(ErrKind::Num),
            } as f64)
        }
        "ISOWEEKNUM" => ok(date(n(0)?)?.iso_week().week() as f64),
        "WEEKNUM" => {
            let d = date(n(0)?)?;
            let ty = on(1, 1.0)? as i64;
            let start = match ty {
                21 => return ok(d.iso_week().week() as f64),
                1 | 17 => 6,
                2 | 11 => 0,
                12..=16 => ty - 11,
                _ => return Err(ErrKind::Num),
            };
            let jan = NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap().weekday().num_days_from_monday() as i64;
            ok(((d.ordinal0() as i64 + (jan - start).rem_euclid(7)) / 7 + 1) as f64)
        }
        "EDATE" | "EOMONTH" => {
            let end = name == "EOMONTH";
            let d = date(n(0)?)?;
            let k = int(1)? + end as i64;
            let d = if end { d.with_day(1).unwrap() } else { d };
            let m = Months::new(k.unsigned_abs().min(200_000) as u32);
            let r = if k >= 0 { d.checked_add_months(m) } else { d.checked_sub_months(m) };
            positive(numfmt::date_to_serial(r.ok_or(ErrKind::Num)?) - end as u8 as f64)
        }
        "DAYS" => ok(n(0)?.floor() - n(1)?.floor()),
        "DAYS360" => ok(days360(date(n(0)?)?, date(n(1)?)?)),
        "YEARFRAC" => {
            let (x, y) = (n(0)?.floor(), n(1)?.floor());
            let (a, z) = (x.min(y), x.max(y));
            let (da, dz) = (date(a)?, date(z)?);
            ok(match on(2, 0.0)? as i32 {
                0 | 4 => days360(da, dz) / 360.0,
                1 => {
                    let leap = |y| NaiveDate::from_ymd_opt(y, 2, 29).is_some();
                    let days: f64 = (da.year()..=dz.year()).map(|y| if leap(y) { 366.0 } else { 365.0 }).sum();
                    (z - a) / (days / (dz.year() - da.year() + 1) as f64)
                }
                2 => (z - a) / 360.0,
                3 => (z - a) / 365.0,
                _ => return Err(ErrKind::Num),
            })
        }
        "DATEDIF" => {
            let (a, z) = (n(0)?.floor(), n(1)?.floor());
            if a > z {
                return Err(ErrKind::Num);
            }
            let (da, dz) = (date(a)?, date(z)?);
            let months =
                (dz.year() - da.year()) * 12 + dz.month() as i32 - da.month() as i32 - (dz.day() < da.day()) as i32;
            let since = |m: i32| z - numfmt::date_to_serial(da + Months::new(m as u32));
            ok(match t(2)?.to_uppercase().as_str() {
                "Y" => (months / 12) as f64,
                "M" => months as f64,
                "D" => z - a,
                "YM" => (months % 12) as f64,
                "MD" => since(months),
                "YD" => since(months / 12 * 12),
                _ => return Err(ErrKind::Num),
            })
        }

        // Finance
        "PMT" => ok(pmt(n(0)?, n(1)?, n(2)?, on(3, 0.0)?, on(4, 0.0)?)),
        "FV" => ok(fv(n(0)?, n(1)?, n(2)?, on(3, 0.0)?, on(4, 0.0)?)),
        "PV" => {
            let (r, k, p, f, ty) = (n(0)?, n(1)?, n(2)?, on(3, 0.0)?, on(4, 0.0)?);
            if r == 0.0 {
                return ok(-(f + p * k));
            }
            let q = (1.0 + r).powf(k);
            ok(-(f + p * (1.0 + r * ty) * (q - 1.0) / r) / q)
        }
        "IPMT" | "PPMT" => {
            let (r, per, k, pv, f, ty) = (n(0)?, n(1)?, n(2)?, n(3)?, on(4, 0.0)?, on(5, 0.0)?);
            if per < 1.0 || per > k {
                return Err(ErrKind::Num);
            }
            let i = ipmt(r, per, k, pv, f, ty);
            ok(if name == "IPMT" { i } else { pmt(r, k, pv, f, ty) - i })
        }
        "NPER" => {
            let (r, p, pv, f, ty) = (n(0)?, n(1)?, n(2)?, on(3, 0.0)?, on(4, 0.0)?);
            if r == 0.0 {
                return if p == 0.0 { Err(ErrKind::Div0) } else { ok(-(pv + f) / p) };
            }
            let q = p * (1.0 + r * ty) / r;
            ok(((q - f) / (q + pv)).ln() / (1.0 + r).ln())
        }
        "RATE" => {
            let (k, p, pv, f, ty) = (n(0)?, n(1)?, n(2)?, on(3, 0.0)?, on(4, 0.0)?);
            let g = |r: f64| fv(r, k, p, pv, ty) - f;
            let mut r = on(5, 0.1)?;
            for _ in 0..200 {
                let d = (g(r + 1e-7) - g(r - 1e-7)) / 2e-7;
                let next = (r - g(r) / d).max(-0.999_999);
                if !next.is_finite() {
                    return Err(ErrKind::Num);
                }
                if (next - r).abs() < 1e-11 {
                    return ok(next);
                }
                r = next;
            }
            Err(ErrKind::Num)
        }
        "SLN" if n(2)? == 0.0 => Err(ErrKind::Div0),
        "SLN" => ok((n(0)? - n(1)?) / n(2)?),
        "SYD" => {
            let (l, p) = (n(2)?, n(3)?);
            if p < 1.0 || p > l {
                return Err(ErrKind::Num);
            }
            ok((n(0)? - n(1)?) * (l - p + 1.0) * 2.0 / (l * (l + 1.0)))
        }
        "DDB" => {
            let (c, sv, l, p, f) = (n(0)?, n(1)?, n(2)?, n(3)?, on(4, 2.0)?);
            if p < 1.0 || p > l || l > 1e6 {
                return Err(ErrKind::Num);
            }
            let (mut book, mut dep) = (c, 0.0);
            for _ in 0..p as u32 {
                dep = (book * (f / l).min(1.0)).min(book - sv).max(0.0);
                book -= dep;
            }
            ok(dep)
        }
        "EFFECT" | "NOMINAL" => {
            let (r, k) = (n(0)?, n(1)?.floor());
            if r <= 0.0 || k < 1.0 {
                return Err(ErrKind::Num);
            }
            ok(if name == "EFFECT" { (1.0 + r / k).powf(k) - 1.0 } else { ((1.0 + r).powf(1.0 / k) - 1.0) * k })
        }

        // Information
        "ISNUMBER" => b(matches!(v[0], Value::Num(_))),
        "ISTEXT" => b(matches!(v[0], Value::Text(_))),
        "ISNONTEXT" => b(!matches!(v[0], Value::Text(_))),
        "ISLOGICAL" => b(matches!(v[0], Value::Bool(_))),
        "ISBLANK" => b(v[0].is_empty()),
        "ISERROR" => b(matches!(v[0], Value::Err(_))),
        "ISERR" => b(matches!(v[0], Value::Err(e) if e != ErrKind::NA)),
        "ISNA" => b(v[0] == Value::Err(ErrKind::NA)),
        "ISEVEN" => b(n(0)?.trunc() % 2.0 == 0.0),
        "ISODD" => b(n(0)?.trunc() % 2.0 != 0.0),
        "ERROR.TYPE" => match &v[0] {
            Value::Err(e) => ok(match e {
                ErrKind::Null => 1.0,
                ErrKind::Div0 => 2.0,
                ErrKind::Value => 3.0,
                ErrKind::Ref | ErrKind::Circ => 4.0,
                ErrKind::Name => 5.0,
                ErrKind::Num => 6.0,
                ErrKind::NA => 7.0,
                ErrKind::Spill => 9.0,
                ErrKind::Calc => 14.0,
            }),
            _ => Err(ErrKind::NA),
        },
        "TYPE" => ok(match &v[0] {
            Value::Num(_) | Value::Empty => 1.0,
            Value::Text(_) => 2.0,
            Value::Bool(_) => 4.0,
            Value::Err(_) => 16.0,
        }),
        "NA" => Err(ErrKind::NA),
        _ => Err(ErrKind::Name),
    }
}

/// US (NASD) 30/360 day count.
fn days360(a: NaiveDate, z: NaiveDate) -> f64 {
    let (d1, mut d2) = (a.day() as i32, z.day() as i32);
    if d2 == 31 && d1 >= 30 {
        d2 = 30;
    }
    let months = (z.year() - a.year()) * 12 + z.month() as i32 - a.month() as i32;
    (months * 30 + d2 - d1.min(30)) as f64
}
