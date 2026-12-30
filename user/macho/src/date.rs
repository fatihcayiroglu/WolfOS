//! Dates as `<time.h>` has them, without time zones: all here is UTC.

use alloc::{format, vec::Vec};

/// `struct tm`; the zone's name is an address.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tm {
    pub sec: i32,
    pub min: i32,
    pub hour: i32,
    pub mday: i32,
    pub mon: i32,
    pub year: i32,
    pub wday: i32,
    pub yday: i32,
    pub isdst: i32,
    pub gmtoff: i64,
    pub zone: usize,
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAY: i64 = 86400;

fn leap(year: i64) -> bool {
    year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0
}
fn before(year: i64, month: i64) -> i64 {
    [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][month as usize] + i64::from(month > 1 && leap(year))
}
/// Days from 1970 to a year's first.
fn first(year: i64) -> i64 {
    let y = year - 1;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) - 719_162
}

/// The date `seconds` after 1970; None if its year has no place.
pub fn split(seconds: i64) -> Option<Tm> {
    let (days, rest) = (seconds.div_euclid(DAY), seconds.rem_euclid(DAY));
    let mut year = 1970 + (days as f64 / 365.2425) as i64;
    while days < first(year) {
        year -= 1;
    }
    while days >= first(year + 1) {
        year += 1;
    }
    let day = days - first(year);
    let month = (0..12).rev().find(|&m| before(year, m) <= day).unwrap_or(0);
    Some(Tm {
        sec: (rest % 60) as i32,
        min: (rest / 60 % 60) as i32,
        hour: (rest / 3600) as i32,
        mday: (day - before(year, month) + 1) as i32,
        mon: month as i32,
        year: i32::try_from(year - 1900).ok()?,
        wday: (days + 4).rem_euclid(7) as i32,
        yday: day as i32,
        ..Tm::default()
    })
}

/// The seconds of a date whose parts may be too large or negative.
pub fn join(tm: &Tm) -> i64 {
    let months = i64::from(tm.year) * 12 + 22800 + i64::from(tm.mon);
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12));
    (first(year) + before(year, month) + i64::from(tm.mday) - 1) * DAY + i64::from(tm.hour) * 3600 + i64::from(tm.min) * 60 + i64::from(tm.sec)
}

/// The week of a year whose weeks begin on Monday and belong to where most of
/// them is, and that year.
fn week(tm: &Tm) -> (i64, i64) {
    let year = i64::from(tm.year) + 1900;
    // Its Thursday says whose it is.
    let thursday = i64::from(tm.yday) - i64::from((tm.wday + 6).rem_euclid(7)) + 3;
    let long = |year| 365 + i64::from(leap(year));
    if thursday < 0 {
        ((thursday + long(year - 1)) / 7 + 1, year - 1)
    } else if thursday >= long(year) {
        ((thursday - long(year)) / 7 + 1, year + 1)
    } else {
        (thursday / 7 + 1, year)
    }
}

fn name<'a>(names: &[&'a str], at: i32) -> &'a str {
    usize::try_from(at).ok().and_then(|at| names.get(at).copied()).unwrap_or("?")
}

/// `strftime` in the C locale.
pub fn write(form: &[u8], tm: &Tm, zone: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = form;
    while let Some((&c, after)) = rest.split_first() {
        rest = after;
        if c != b'%' {
            out.push(c);
            continue;
        }
        while let [b'E' | b'O', after @ ..] = rest {
            rest = after;
        }
        let Some((&kind, after)) = rest.split_first() else {
            out.push(b'%');
            break;
        };
        rest = after;
        let year = i64::from(tm.year) + 1900;
        let half = if tm.hour % 12 == 0 { 12 } else { tm.hour % 12 };
        let whole = |form: &[u8]| write(form, tm, zone);
        out.extend(match kind {
            b'a' => name(&DAYS, tm.wday).as_bytes()[..name(&DAYS, tm.wday).len().min(3)].to_vec(),
            b'A' => name(&DAYS, tm.wday).into(),
            b'b' | b'h' => name(&MONTHS, tm.mon).as_bytes()[..name(&MONTHS, tm.mon).len().min(3)].to_vec(),
            b'B' => name(&MONTHS, tm.mon).into(),
            b'c' => whole(b"%a %b %e %H:%M:%S %Y"),
            b'C' => format!("{:02}", year.div_euclid(100)).into(),
            b'd' => format!("{:02}", tm.mday).into(),
            b'D' | b'x' => whole(b"%m/%d/%y"),
            b'e' => format!("{:2}", tm.mday).into(),
            b'F' => whole(b"%Y-%m-%d"),
            b'g' => format!("{:02}", week(tm).1.rem_euclid(100)).into(),
            b'G' => format!("{}", week(tm).1).into(),
            b'H' => format!("{:02}", tm.hour).into(),
            b'I' => format!("{half:02}").into(),
            b'j' => format!("{:03}", tm.yday + 1).into(),
            b'k' => format!("{:2}", tm.hour).into(),
            b'l' => format!("{half:2}").into(),
            b'm' => format!("{:02}", tm.mon + 1).into(),
            b'M' => format!("{:02}", tm.min).into(),
            b'n' => b"\n".into(),
            b'p' => if tm.hour >= 12 { b"PM" } else { b"AM" }.into(),
            b'r' => whole(b"%I:%M:%S %p"),
            b'R' => whole(b"%H:%M"),
            b's' => format!("{}", join(tm) - tm.gmtoff).into(),
            b'S' => format!("{:02}", tm.sec).into(),
            b't' => b"\t".into(),
            b'T' | b'X' => whole(b"%H:%M:%S"),
            b'u' => format!("{}", if tm.wday == 0 { 7 } else { tm.wday }).into(),
            b'U' => format!("{:02}", (tm.yday + 7 - tm.wday) / 7).into(),
            b'v' => whole(b"%e-%b-%Y"),
            b'V' => format!("{:02}", week(tm).0).into(),
            b'w' => format!("{}", tm.wday).into(),
            b'W' => format!("{:02}", (tm.yday + 7 - (tm.wday + 6).rem_euclid(7)) / 7).into(),
            b'y' => format!("{:02}", year.rem_euclid(100)).into(),
            b'Y' => format!("{year}").into(),
            b'z' => {
                let minutes = tm.gmtoff / 60;
                format!("{}{:02}{:02}", if minutes < 0 { '-' } else { '+' }, minutes.abs() / 60, minutes.abs() % 60).into()
            }
            b'Z' => zone.into(),
            b'+' => whole(b"%a %b %e %H:%M:%S %Z %Y"),
            b'%' => b"%".into(),
            other => [b'%', other].into(),
        });
    }
    out
}

/// A number at the begin of `text`, of at most `most` digits, and between two.
fn number(text: &mut &[u8], most: usize, from: i32, to: i32) -> Option<i32> {
    let count = text.iter().take(most).take_while(|b| b.is_ascii_digit()).count();
    let value = core::str::from_utf8(&text[..count]).ok()?.parse().ok()?;
    *text = &text[count..];
    (from..=to).contains(&value).then_some(value)
}
fn blanks(text: &mut &[u8]) {
    *text = text.trim_ascii_start();
}
/// One of these names, whole or its first three letters.
fn which(text: &mut &[u8], names: &[&str]) -> Option<i32> {
    for (n, name) in names.iter().enumerate() {
        for length in [name.len(), 3] {
            if text.get(..length).is_some_and(|t| t.eq_ignore_ascii_case(&name.as_bytes()[..length])) {
                *text = &text[length..];
                return Some(n as i32);
            }
        }
    }
    None
}

/// `strptime`: fills `tm` with what `form` has, and says how much was read.
pub fn read(text: &[u8], form: &[u8], tm: &mut Tm) -> Option<usize> {
    let mut rest = text;
    let mut seen = Seen::default();
    follow(&mut rest, form, tm, &mut seen)?;
    if let Some(half) = seen.afternoon {
        tm.hour = tm.hour % 12 + if half { 12 } else { 0 };
    }
    if let Some(century) = seen.century {
        tm.year = (century - 19) * 100 + if seen.short { tm.year.rem_euclid(100) } else { 0 };
    }
    // What follows from the others.
    if seen.year && seen.day && seen.month {
        let whole = split(join(&Tm { hour: 0, min: 0, sec: 0, ..*tm }))?;
        (tm.wday, tm.yday) = (whole.wday, whole.yday);
    } else if seen.year && seen.of_year {
        let whole = split(join(&Tm { mon: 0, mday: tm.yday + 1, hour: 0, min: 0, sec: 0, ..*tm }))?;
        (tm.wday, tm.mon, tm.mday) = (whole.wday, whole.mon, whole.mday);
    }
    Some(text.len() - rest.len())
}

#[derive(Default)]
struct Seen {
    year: bool,
    month: bool,
    day: bool,
    of_year: bool,
    short: bool,
    century: Option<i32>,
    afternoon: Option<bool>,
}

fn follow(text: &mut &[u8], form: &[u8], tm: &mut Tm, seen: &mut Seen) -> Option<()> {
    let mut form = form;
    while let Some((&c, after)) = form.split_first() {
        form = after;
        if c.is_ascii_whitespace() {
            blanks(text);
            continue;
        }
        if c != b'%' {
            *text = text.strip_prefix(&[c])?;
            continue;
        }
        while let [b'E' | b'O', after @ ..] = form {
            form = after;
        }
        let (&kind, after) = form.split_first()?;
        form = after;
        if !matches!(kind, b'%' | b'Z') {
            blanks(text);
        }
        match kind {
            b'%' => *text = text.strip_prefix(b"%")?,
            b'a' | b'A' => tm.wday = which(text, &DAYS)?,
            b'b' | b'B' | b'h' => (tm.mon, seen.month) = (which(text, &MONTHS)?, true),
            b'c' => follow(text, b"%a %b %e %H:%M:%S %Y", tm, seen)?,
            b'C' => (seen.century, seen.year) = (Some(number(text, 2, 0, 99)?), true),
            b'd' | b'e' => (tm.mday, seen.day) = (number(text, 2, 1, 31)?, true),
            b'D' | b'x' => follow(text, b"%m/%d/%y", tm, seen)?,
            b'F' => follow(text, b"%Y-%m-%d", tm, seen)?,
            b'H' | b'k' => tm.hour = number(text, 2, 0, 23)?,
            b'I' | b'l' => tm.hour = number(text, 2, 1, 12)?,
            b'j' => (tm.yday, seen.of_year) = (number(text, 3, 1, 366)? - 1, true),
            b'm' => (tm.mon, seen.month) = (number(text, 2, 1, 12)? - 1, true),
            b'M' => tm.min = number(text, 2, 0, 59)?,
            b'n' | b't' => {}
            b'p' => {
                let (half, letters) = (*text.first()?, text.get(1)?);
                if !letters.eq_ignore_ascii_case(&b'm') {
                    return None;
                }
                seen.afternoon = Some(match half.to_ascii_lowercase() {
                    b'a' => false,
                    b'p' => true,
                    _ => return None,
                });
                *text = &text[2..];
            }
            b'r' => follow(text, b"%I:%M:%S %p", tm, seen)?,
            b'R' => follow(text, b"%H:%M", tm, seen)?,
            b's' => {
                let minus = text.first() == Some(&b'-');
                let digits = &text[usize::from(minus)..];
                let count = digits.iter().take_while(|b| b.is_ascii_digit()).count();
                let value: i64 = core::str::from_utf8(&digits[..count]).ok()?.parse().ok()?;
                *text = &digits[count..];
                *tm = split(if minus { -value } else { value })?;
            }
            b'S' => tm.sec = number(text, 2, 0, 60)?,
            b'T' | b'X' => follow(text, b"%H:%M:%S", tm, seen)?,
            b'u' => tm.wday = number(text, 1, 1, 7)? % 7,
            b'w' => tm.wday = number(text, 1, 0, 6)?,
            b'U' | b'W' | b'V' => {
                number(text, 2, 0, 53)?;
            }
            b'y' => {
                let year = number(text, 2, 0, 99)?;
                (tm.year, seen.year, seen.short) = (if year < 69 { year + 100 } else { year }, true, true);
            }
            b'Y' => (tm.year, seen.year) = (number(text, 4, 0, 9999)? - 1900, true),
            b'z' => {
                if let Some(rest) = text.strip_prefix(b"Z") {
                    (*text, tm.gmtoff) = (rest, 0);
                    continue;
                }
                let minus = match text.first()? {
                    b'-' => true,
                    b'+' => false,
                    _ => return None,
                };
                *text = &text[1..];
                let hours = number(text, 2, 0, 24)?;
                *text = text.strip_prefix(b":").unwrap_or(text);
                let seconds = i64::from(hours * 3600 + number(text, 2, 0, 59)? * 60);
                tm.gmtoff = if minus { -seconds } else { seconds };
            }
            b'Z' => {
                let count = text.iter().take_while(|b| b.is_ascii_uppercase()).count();
                if !matches!(&text[..count], b"UTC" | b"GMT" | b"Z") {
                    return None;
                }
                (*text, tm.gmtoff, tm.isdst) = (&text[count..], 0, 0);
            }
            _ => return None,
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;

    #[test]
    fn seconds_and_dates() {
        for (seconds, want) in [
            (0, "1970-01-01 00:00:00 Thu 001"),
            (951_827_696, "2000-02-29 12:34:56 Tue 060"),
            (-1, "1969-12-31 23:59:59 Wed 365"),
            (4_107_542_399, "2100-02-28 23:59:59 Sun 059"),
            (-62_135_596_800, "1-01-01 00:00:00 Mon 001"),
            (1_735_689_599, "2024-12-31 23:59:59 Tue 366"),
        ] {
            let tm = split(seconds).unwrap();
            assert_eq!(String::from_utf8(write(b"%F %T %a %j", &tm, "UTC")).unwrap(), want);
            assert_eq!(join(&tm), seconds);
        }
        assert_eq!(join(&Tm { year: 125, mon: 14, mday: 0, hour: -1, ..Tm::default() }), join(&Tm { year: 126, mon: 1, mday: 27, hour: 23, ..Tm::default() }));
        assert_eq!(split(i64::MAX), None);
    }

    #[test]
    fn a_date_is_written() {
        let tm = split(1_736_121_845).unwrap();
        for (form, want) in [
            ("%c|%D|%r|%R", "Mon Jan  6 00:04:05 2025|01/06/25|12:04:05 AM|00:04"),
            ("%U %V %W %G %g %u %w %C", "01 02 01 2025 25 1 1 20"),
            ("%s %z %Z %e %k %l %%%n%t", "1736121845 +0000 UTC  6  0 12 %\n\t"),
            ("%A %B %h %Ey %Od", "Monday January Jan 25 06"),
        ] {
            assert_eq!(String::from_utf8(write(form.as_bytes(), &tm, "UTC")).unwrap(), want);
        }
        // Weeks at a year's end.
        for (seconds, want) in [(1_735_689_599, "2025 01"), (1_609_459_200, "2020 53"), (1_640_995_200, "2021 52")] {
            assert_eq!(write(b"%G %V", &split(seconds).unwrap(), ""), want.as_bytes());
        }
    }

    #[test]
    fn a_date_is_read() {
        let mut tm = Tm::default();
        assert_eq!(read(b"2015-03-05T23:51:47Z!", b"%Y-%m-%dT%H:%M:%SZ", &mut tm), Some(20));
        assert_eq!((join(&tm), tm.wday, tm.yday), (1_425_599_507, 4, 63));
        let mut tm = Tm::default();
        assert_eq!(read(b"Thu, 05 Mar 15 11:51:47 pm +0130", b"%a, %d %b %y %I:%M:%S %p %z", &mut tm), Some(32));
        assert_eq!((join(&tm), tm.gmtoff), (1_425_599_507, 5400));
        let mut tm = Tm::default();
        assert_eq!(read(b"2024 366", b"%Y %j", &mut tm), Some(8));
        assert_eq!((tm.mon, tm.mday, tm.wday), (11, 31, 2));
        for (text, form) in [("2015", "%Y-%m"), ("13", "%m"), ("x", "%d"), ("Foo", "%a"), ("1", "%q"), ("", "%p")] {
            assert_eq!(read(text.as_bytes(), form.as_bytes(), &mut Tm::default()), None);
        }
    }
}
