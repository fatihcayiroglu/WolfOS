//! Dates and times written after a picture: `dddd, MMMM d, yyyy`, `h:mm tt`.

use alloc::string::String;
use core::fmt::Write;

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Year, month, weekday, day, hour, minute, second, as Windows has them.
pub type Parts = [u16; 8];

/// Letters mean parts of the time, what is in `'` is itself. None for a month
/// or a weekday that there is not.
pub fn written(picture: &str, time: &Parts, date: bool) -> Option<String> {
    let [year, month, weekday, day, hour, minute, second, _] = *time;
    let month_name = *MONTHS.get(usize::from(month).checked_sub(1)?)?;
    let day_name = *DAYS.get(usize::from(weekday))?;
    let mut out = String::new();
    let mut rest = picture;
    while let Some(c) = rest.chars().next() {
        if c == '\'' {
            rest = &rest[1..];
            loop {
                let Some(end) = rest.find('\'') else {
                    out += rest;
                    return Some(out);
                };
                out += &rest[..end];
                rest = &rest[end + 1..];
                // Two are one that is meant.
                let Some(more) = rest.strip_prefix('\'') else { break };
                out.push('\'');
                rest = more;
            }
            continue;
        }
        let count = rest.chars().take_while(|&o| o == c).count();
        let number = |out: &mut String, n: u16| {
            let _ = if count == 1 { write!(out, "{n}") } else { write!(out, "{n:02}") };
        };
        match (c, date) {
            ('d', true) => match count {
                1 | 2 => number(&mut out, day),
                3 => out += &day_name[..3],
                _ => out += day_name,
            },
            ('M', true) => match count {
                1 | 2 => number(&mut out, month),
                3 => out += &month_name[..3],
                _ => out += month_name,
            },
            ('y', true) => match count {
                1 | 2 => number(&mut out, year % 100),
                _ => {
                    let _ = write!(out, "{year:04}");
                }
            },
            ('g', true) => out += "A.D.",
            ('h', false) => number(&mut out, (hour + 11) % 12 + 1),
            ('H', false) => number(&mut out, hour),
            ('m', false) => number(&mut out, minute),
            ('s', false) => number(&mut out, second),
            ('t', false) => {
                let half = if hour < 12 { "AM" } else { "PM" };
                out += if count == 1 { &half[..1] } else { half };
            }
            _ => (0..count).for_each(|_| out.push(c)),
        }
        rest = &rest[count * c.len_utf8()..];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures() {
        let time = [2026, 3, 1, 9, 0, 5, 7, 0];
        for (picture, date, text) in [
            ("dddd, MMMM d, yyyy", true, "Monday, March 9, 2026"),
            ("M/d/yy", true, "3/9/26"),
            ("ddd dd.MM.yyyy", true, "Mon 09.03.2026"),
            ("'day' d 'o''clock'", true, "day 9 o'clock"),
            ("h:mm:ss tt", false, "12:05:07 AM"),
            ("HH:mm t", false, "00:05 A"),
            ("ğ 'open", false, "ğ open"),
        ] {
            assert_eq!(written(picture, &time, date).as_deref(), Some(text));
        }
        assert_eq!(written("h", &[2026, 1, 0, 1, 13, 0, 0, 0], false).as_deref(), Some("1"));
        assert_eq!(written("M", &[2026, 13, 0, 1, 13, 0, 0, 0], true), None);
        assert_eq!(written("M", &[0; 8], true), None);
    }
}
