//! Days, weeks, months and years by the Gregorian calendar, and dates written and read by
//! a pattern of Unicode's (ADR-0584). Times are in seconds since the begin of 1970.

use alloc::{format, string::String, vec::Vec};

const DAY: i64 = 86400;
pub const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
pub const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// What a date is counted in, the largest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unit {
    Era,
    Year,
    /// The year that a week belongs to.
    WeekYear,
    Quarter,
    Month,
    WeekOfYear,
    WeekOfMonth,
    /// The how manieth Monday of its month it is.
    WeekdayOrdinal,
    Day,
    Weekday,
    Hour,
    Minute,
    Second,
    Nano,
}
use Unit::*;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub nano: i64,
}
impl Default for Moment {
    fn default() -> Self {
        Self { year: 1, month: 1, day: 1, hour: 0, minute: 0, second: 0, nano: 0 }
    }
}
/// How days are counted: how far the clock is before that of Greenwich, which day a week
/// begins with (Sunday is 1), and how many days of a year its first week has at least.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub ahead: i64,
    pub first: i64,
    pub least: i64,
}
impl Default for Rules {
    fn default() -> Self {
        Self { ahead: 0, first: 1, least: 1 }
    }
}

/// Days from the begin of 1970 to one that is given by its year, month and day.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let months = year.clamp(-400_000, 400_000) * 12 + month - 1;
    // A year from March on has its odd day at the end.
    let months = months - 2;
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12));
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + (153 * month + 2) / 5 + day - 1 - 719_468
}
fn date(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let (all, day) = (day.div_euclid(146_097), day.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    (all * 400 + year + i64::from(month >= 10), if month < 10 { month + 3 } else { month - 9 }, day - (153 * month + 2) / 5 + 1)
}
pub fn month_length(year: i64, month: i64) -> i64 {
    days(year, month + 1, 1) - days(year, month, 1)
}
/// The biggest time that all of this is done with: some hundred thousand years.
const FAR: f64 = 1e13;

fn floor(time: f64) -> f64 {
    let whole = time as i64 as f64;
    if whole > time { whole - 1. } else { whole }
}

impl Rules {
    fn day(&self, time: f64) -> i64 {
        (floor(time.clamp(-FAR, FAR)) as i64 + self.ahead).div_euclid(DAY)
    }
    pub fn split(&self, time: f64) -> Moment {
        let whole = floor(time.clamp(-FAR, FAR));
        let (year, month, day) = date(self.day(time));
        let rest = (whole as i64 + self.ahead).rem_euclid(DAY);
        Moment { year, month, day, hour: rest / 3600, minute: rest / 60 % 60, second: rest % 60, nano: ((time.clamp(-FAR, FAR) - whole) * 1e9) as i64 }
    }
    /// Parts may be more than there are, or less: the 0th of March is the end of February.
    pub fn join(&self, m: &Moment) -> f64 {
        let few = |n: i64| n.clamp(-1 << 40, 1 << 40);
        let day = days(m.year, few(m.month) % 4_000_000, few(m.day));
        (day * DAY + few(m.hour) * 3600 + few(m.minute) * 60 + few(m.second) - self.ahead) as f64 + m.nano as f64 / 1e9
    }
    fn weekday(&self, day: i64) -> i64 {
        (day + 4).rem_euclid(7) + 1
    }
    /// The day that the first week of what begins with `from` begins with.
    fn first_week(&self, from: i64) -> i64 {
        let into = (self.weekday(from) - self.first).rem_euclid(7);
        if 7 - into >= self.least { from - into } else { from - into + 7 }
    }
    fn week(&self, day: i64) -> (i64, i64) {
        let year = date(day).0;
        for year in [year + 1, year, year - 1] {
            let from = self.first_week(days(year, 1, 1));
            if day >= from {
                return (year, (day - from) / 7 + 1);
            }
        }
        (year, 1)
    }
    pub fn part(&self, time: f64, unit: Unit) -> i64 {
        let (day, m) = (self.day(time), self.split(time));
        match unit {
            Era => i64::from(m.year > 0),
            Year => if m.year > 0 { m.year } else { 1 - m.year },
            WeekYear => self.week(day).0,
            Quarter => (m.month - 1) / 3 + 1,
            Month => m.month,
            WeekOfYear => self.week(day).1,
            WeekOfMonth => (day - self.first_week(days(m.year, m.month, 1))).div_euclid(7) + 1,
            WeekdayOrdinal => (m.day - 1) / 7 + 1,
            Day => m.day,
            Weekday => self.weekday(day),
            Hour => m.hour,
            Minute => m.minute,
            Second => m.second,
            Nano => m.nano,
        }
    }
    /// So many later. A month after the end of January is the end of February.
    pub fn add(&self, time: f64, unit: Unit, count: i64) -> f64 {
        let months = |count: i64| {
            let mut m = self.split(time);
            let all = m.year * 12 + m.month - 1 + count.clamp(-4_000_000, 4_000_000);
            (m.year, m.month) = (all.div_euclid(12), all.rem_euclid(12) + 1);
            m.day = m.day.min(month_length(m.year, m.month));
            self.join(&m) - m.nano as f64 / 1e9 + (time - floor(time))
        };
        match unit {
            Era => time,
            Year | WeekYear => months(count.saturating_mul(12)),
            Quarter => months(count.saturating_mul(3)),
            Month => months(count),
            WeekOfYear | WeekOfMonth | WeekdayOrdinal => time + count as f64 * 7. * DAY as f64,
            Day | Weekday => time + count as f64 * DAY as f64,
            Hour => time + count as f64 * 3600.,
            Minute => time + count as f64 * 60.,
            Second => time + count as f64,
            Nano => time + count as f64 / 1e9,
        }
    }
    /// When what it is in began.
    pub fn start(&self, time: f64, unit: Unit) -> f64 {
        let (day, m) = (self.day(time), self.split(time));
        let at = |day: i64| (day * DAY - self.ahead) as f64;
        match unit {
            Era => at(days(1, 1, 1)),
            Year => at(days(m.year, 1, 1)),
            WeekYear => at(self.first_week(days(self.week(day).0, 1, 1))),
            Quarter => at(days(m.year, (m.month - 1) / 3 * 3 + 1, 1)),
            Month => at(days(m.year, m.month, 1)),
            WeekOfYear | WeekOfMonth => at(day - (self.weekday(day) - self.first).rem_euclid(7)),
            WeekdayOrdinal | Day | Weekday => at(day),
            Hour => self.join(&Moment { minute: 0, second: 0, nano: 0, ..m }),
            Minute => self.join(&Moment { second: 0, nano: 0, ..m }),
            Second => floor(time),
            Nano => time,
        }
    }
    /// How many of a unit go by from one time to another; fewer than none if it is before.
    pub fn count(&self, from: f64, to: f64, unit: Unit) -> i64 {
        let long = match unit {
            Era => return 0,
            Year | WeekYear | Quarter | Month => {
                let (a, b) = (self.split(from), self.split(to));
                let each = match unit { Month => 1, Quarter => 3, _ => 12 };
                let mut count = ((b.year - a.year) * 12 + b.month - a.month) / each;
                // One too many, if the day or the hour is not there yet.
                if count > 0 && self.add(from, unit, count) > to {
                    count -= 1;
                } else if count < 0 && self.add(from, unit, count) < to {
                    count += 1;
                }
                return count;
            }
            WeekOfYear | WeekOfMonth | WeekdayOrdinal => 7. * DAY as f64,
            Day | Weekday => DAY as f64,
            Hour => 3600.,
            Minute => 60.,
            Second => 1.,
            Nano => 1e-9,
        };
        ((to - from) / long) as i64
    }
    /// The same in several units, the largest first: a year, two months and three days.
    pub fn between(&self, from: f64, to: f64, units: &[Unit]) -> Vec<(Unit, i64)> {
        let mut units = units.to_vec();
        units.sort();
        let mut at = from;
        units.into_iter().map(|unit| {
            let count = self.count(at, to, unit);
            at = self.add(at, unit, count);
            (unit, count)
        }).collect()
    }
    /// The how manieth it is in what is larger, from one on.
    pub fn place(&self, time: f64, unit: Unit, of: Unit) -> Option<i64> {
        if unit <= of {
            return None;
        }
        Some(match (unit, of) {
            (WeekOfYear | WeekOfMonth, Year) => (self.day(time) - self.first_week(self.day(self.start(time, Year)))).div_euclid(7) + 1,
            (WeekOfYear | WeekOfMonth, Month) => self.part(time, WeekOfMonth),
            _ => self.count(self.start(time, of), self.start(time, unit), unit) + 1,
        })
    }
    /// The first number of a unit in what is larger, and how many there are.
    pub fn range(&self, time: f64, unit: Unit, of: Unit) -> Option<(i64, i64)> {
        if unit <= of || of == Era {
            return None;
        }
        let from = self.start(time, of);
        let end = self.add(from, of, 1);
        if matches!(unit, WeekOfYear | WeekOfMonth) {
            return Some((1, self.place(end - 1., unit, of)?));
        }
        if matches!((unit, of), (Weekday, Month | Year | Quarter)) {
            return Some((1, 7));
        }
        Some((i64::from(unit < Hour), self.count(from, end, unit)))
    }
    /// The day of a week of a year.
    pub fn of_week(&self, year: i64, week: i64, weekday: i64) -> (i64, i64, i64) {
        date(self.first_week(days(year, 1, 1)) + (week - 1) * 7 + (weekday - self.first).rem_euclid(7))
    }
    /// The how manieth Monday of a month; from its end for fewer than none.
    pub fn of_ordinal(&self, year: i64, month: i64, weekday: i64, which: i64) -> (i64, i64, i64) {
        let from = days(year, month, 1);
        if which < 0 {
            let last = days(year, month + 1, 1) - 1;
            return date(last - (self.weekday(last) - weekday).rem_euclid(7) + (which + 1) * 7);
        }
        date(from + (weekday - self.weekday(from)).rem_euclid(7) + (which - 1) * 7)
    }
}

/// `+0300`, `+03:00`, or `Z` if there is nothing to say.
pub fn zone(ahead: i64, colon: bool, short: bool) -> String {
    if ahead == 0 && short {
        return "Z".into();
    }
    let (sign, size) = (if ahead < 0 { '-' } else { '+' }, ahead.abs() / 60);
    format!("{sign}{:02}{}{:02}", size / 60, if colon { ":" } else { "" }, size % 60)
}
pub fn zone_name(ahead: i64) -> String {
    let size = ahead.abs() / 60;
    match (ahead, size % 60) {
        (0, _) => "GMT".into(),
        (_, 0) => format!("GMT{}{}", if ahead < 0 { '-' } else { '+' }, size / 60),
        (_, part) => format!("GMT{}{}:{part:02}", if ahead < 0 { '-' } else { '+' }, size / 60),
    }
}

/// A pattern in pieces: a letter and how many there are of it, or what stands for itself.
enum Piece {
    Part(char, usize),
    Text(char),
}
fn pieces(pattern: &str) -> Vec<Piece> {
    let letters: Vec<char> = pattern.chars().collect();
    let (mut at, mut out, mut quoted) = (0, Vec::new(), false);
    while let Some(&letter) = letters.get(at) {
        if letter == '\'' {
            if letters.get(at + 1) == Some(&'\'') {
                out.push(Piece::Text('\''));
                at += 1;
            } else {
                quoted = !quoted;
            }
            at += 1;
        } else if quoted || !letter.is_ascii_alphabetic() {
            out.push(Piece::Text(letter));
            at += 1;
        } else {
            let count = letters[at..].iter().take_while(|&&one| one == letter).count();
            out.push(Piece::Part(letter, count));
            at += count;
        }
    }
    out
}
/// A name whole, its first three letters, or its first alone.
fn cut(name: &str, count: usize) -> &str {
    match count {
        4 => name,
        5 => &name[..1],
        6 => &name[..2],
        _ => &name[..3],
    }
}
impl Rules {
    pub fn write(&self, time: f64, pattern: &str) -> String {
        let m = self.split(time);
        let mut out = String::new();
        for piece in pieces(pattern) {
            let (letter, count) = match piece {
                Piece::Text(letter) => {
                    out.push(letter);
                    continue;
                }
                Piece::Part(letter, count) => (letter, count),
            };
            let year = self.part(time, Year);
            let number = match letter {
                'y' | 'u' if count == 2 => year % 100,
                'y' => year,
                'u' => m.year,
                'Y' if count == 2 => self.part(time, WeekYear).rem_euclid(100),
                'Y' => self.part(time, WeekYear),
                'Q' | 'q' if count < 3 => self.part(time, Quarter),
                'M' | 'L' if count < 3 => m.month,
                'w' => self.part(time, WeekOfYear),
                'W' => self.part(time, WeekOfMonth),
                'd' => m.day,
                'D' => self.day(time) - days(m.year, 1, 1) + 1,
                'F' => self.part(time, WeekdayOrdinal),
                'e' | 'c' if count < 3 => (self.part(time, Weekday) - self.first).rem_euclid(7) + 1,
                'H' => m.hour,
                'k' => if m.hour == 0 { 24 } else { m.hour },
                'K' => m.hour % 12,
                'h' => (m.hour + 11) % 12 + 1,
                'm' => m.minute,
                's' => m.second,
                'S' => {
                    // Seconds since 1970 have no more than about a millionth.
                    let digits = format!("{:06}", ((m.nano + 500) / 1000).min(999_999));
                    out.extend(digits.chars().chain(core::iter::repeat('0')).take(count));
                    continue;
                }
                'A' => m.hour * 3_600_000 + m.minute * 60_000 + m.second * 1000 + m.nano / 1_000_000,
                _ => {
                    match letter {
                        'G' => out += match (count, m.year > 0) {
                            (4, true) => "Anno Domini",
                            (4, false) => "Before Christ",
                            (_, true) => "AD",
                            _ => "BC",
                        },
                        'Q' | 'q' => {
                            let quarter = self.part(time, Quarter);
                            out += &if count == 3 { format!("Q{quarter}") } else { format!("{} quarter", ["1st", "2nd", "3rd", "4th"][quarter as usize - 1]) };
                        }
                        'M' | 'L' => out += cut(MONTHS[m.month as usize - 1], count),
                        'E' | 'e' | 'c' => out += cut(DAYS[self.part(time, Weekday) as usize - 1], count),
                        'a' | 'b' | 'B' => out += if m.hour < 12 { "AM" } else { "PM" },
                        'z' | 'v' | 'V' => out += &zone_name(self.ahead),
                        'O' => out += &zone_name(self.ahead),
                        'Z' if count == 4 => out += &if self.ahead == 0 { "GMT".into() } else { format!("GMT{}", zone(self.ahead, true, false)) },
                        'Z' => out += &zone(self.ahead, count == 5, count == 5),
                        'X' | 'x' => {
                            let said = zone(self.ahead, count == 3 || count == 5, letter == 'X');
                            out += said.strip_suffix("00").filter(|_| count == 1).unwrap_or(&said);
                        }
                        // A letter that means nothing says nothing.
                        _ => {}
                    }
                    continue;
                }
            };
            out += &format!("{number:0count$}");
        }
        out
    }
    /// The time that a text says, and what of the text is left. What it does not say is as at
    /// the begin of 2000. `easy` takes a 31st of February for the 3rd of March.
    pub fn read<'a>(&self, text: &'a str, pattern: &str, easy: bool) -> Option<(f64, &'a str)> {
        let pieces = pieces(pattern);
        let mut m = Moment { year: 2000, ..Moment::default() };
        let (mut rest, mut rules, mut noon, mut half, mut is_before) = (text, *self, None, None, false);
        for (n, piece) in pieces.iter().enumerate() {
            let (letter, count) = match *piece {
                Piece::Text(letter) if letter.is_whitespace() => {
                    let next = rest.trim_start();
                    if next.len() == rest.len() && !easy && !rest.is_empty() {
                        return None;
                    }
                    rest = next;
                    continue;
                }
                Piece::Text(letter) => {
                    rest = rest.strip_prefix(letter)?;
                    continue;
                }
                Piece::Part(letter, count) => (letter, count),
            };
            let mut names = |all: &[&str]| {
                // The whole name if it is there, or its first three letters.
                let found = [usize::MAX, 3].into_iter().find_map(|most| all.iter().position(|name| {
                    let name = &name[..name.len().min(most)];
                    rest.get(..name.len()).is_some_and(|part| part.eq_ignore_ascii_case(name))
                }).map(|n| (n, all[n].len().min(most))))?;
                rest = &rest[found.1..];
                Some(found.0 as i64)
            };
            match letter {
                'M' | 'L' if count >= 3 => m.month = names(&MONTHS)? + 1,
                'E' => {
                    names(&DAYS)?;
                }
                'e' | 'c' if count >= 3 => {
                    names(&DAYS)?;
                }
                'a' => half = Some(names(&["AM", "PM"])?),
                'G' => is_before = names(&["BC", "AD"])? == 0,
                'z' | 'Z' | 'X' | 'x' | 'v' | 'V' | 'O' => {
                    let (ahead, left) = read_zone(rest)?;
                    (rules.ahead, rest) = (ahead, left);
                }
                _ => {
                    // Digits that go on belong to the next part, if that is one of digits.
                    let next = matches!(pieces.get(n + 1), Some(Piece::Part(next, many)) if "yYudHhKkmsSD".contains(*next) || *next == 'M' && *many < 3);
                    let minus = usize::from(rest.starts_with('-') && "yu".contains(letter));
                    let digits = rest[minus..].bytes().take_while(u8::is_ascii_digit).take(if next || letter == 'S' { count } else { 18 }).count();
                    let said = &rest[minus..minus + digits];
                    let number: i64 = said.parse().ok()?;
                    let number = if minus == 1 { -number } else { number };
                    rest = &rest[minus + digits..];
                    match letter {
                        // Of the last fifty years of 1900, or the first of 2000.
                        'y' if count == 2 && digits == 2 => m.year = number + if number < 50 { 2000 } else { 1900 },
                        'y' | 'u' | 'Y' => m.year = number,
                        'M' | 'L' => m.month = number,
                        'd' => m.day = number,
                        'D' => (m.month, m.day) = (1, number),
                        'H' => m.hour = number,
                        'k' => m.hour = number % 24,
                        'h' | 'K' => noon = Some(number),
                        'm' => m.minute = number,
                        's' => m.second = number,
                        'S' => m.nano = format!("{said:0<9}")[..9].parse().ok()?,
                        'e' | 'c' | 'Q' | 'q' | 'F' | 'w' | 'W' => {}
                        _ => return None,
                    }
                }
            }
        }
        if let Some(hour) = noon {
            if !easy && hour > 12 {
                return None;
            }
            m.hour = hour % 12 + half.unwrap_or(0) * 12;
        }
        if is_before {
            m.year = 1 - m.year;
        }
        let is_there = (1..=12).contains(&m.month) && (0..24).contains(&m.hour) && (0..60).contains(&m.minute) && (0..=60).contains(&m.second);
        let has_day = m.day >= 1 && (m.day <= month_length(m.year, m.month.clamp(1, 12)) || pattern.contains('D') && m.day <= 366);
        (easy || is_there && has_day).then(|| (rules.join(&m), rest))
    }
}
/// `Z`, `GMT`, `UTC`, `+0300`, `+03:00`, `+3`, or both, and what is left.
pub fn read_zone(text: &str) -> Option<(i64, &str)> {
    let rest = ["GMT", "UTC", "Z"].iter().find_map(|name| text.strip_prefix(name));
    let left = rest.unwrap_or(text);
    let sign = match left.bytes().next() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return rest.map(|rest| (0, rest)),
    };
    let all = &left[1..];
    let digits = all.bytes().take_while(u8::is_ascii_digit).count();
    let two = |text: &str| text.get(..2)?.bytes().all(|b| b.is_ascii_digit()).then(|| text[..2].parse::<i64>().ok())?;
    let (hours, minutes, used) = match digits {
        1 | 2 => {
            let minutes = all[digits..].strip_prefix(':').and_then(two);
            (all[..digits].parse().ok()?, minutes.unwrap_or(0), digits + if minutes.is_some() { 3 } else { 0 })
        }
        4 => (two(all)?, two(&all[2..])?, 4),
        _ => return None,
    };
    (hours <= 18 && minutes < 60).then(|| (sign * (hours * 3600 + minutes * 60), &all[used..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC: Rules = Rules { ahead: 0, first: 1, least: 1 };
    const ISO: Rules = Rules { ahead: 0, first: 2, least: 4 };

    fn at(text: &str) -> f64 {
        UTC.read(text, if text.len() > 10 { "yyyy-MM-dd HH:mm:ss" } else { "yyyy-MM-dd" }, false).unwrap().0
    }
    fn said(time: f64) -> String {
        UTC.write(time, "yyyy-MM-dd HH:mm:ss")
    }

    #[test]
    fn days_go_there_and_back() {
        assert_eq!((days(1970, 1, 1), days(2000, 3, 1), days(1, 1, 1)), (0, 11017, -719_162));
        for day in (-800_000..800_000).step_by(137) {
            let (year, month, of) = date(day);
            assert_eq!(days(year, month, of), day);
            assert!((1..=12).contains(&month) && (1..=month_length(year, month)).contains(&of));
        }
        assert_eq!((month_length(2024, 2), month_length(1900, 2), month_length(2023, 12)), (29, 28, 31));
        assert_eq!(UTC.join(&Moment { year: 2024, month: 14, day: 0, ..Moment::default() }), at("2025-01-31"));
    }
    #[test]
    fn times_are_added_and_counted() {
        assert_eq!(said(UTC.add(at("2024-01-31 10:00:00"), Month, 1)), "2024-02-29 10:00:00");
        assert_eq!(said(UTC.add(at("2024-02-29"), Year, -1)), "2023-02-28 00:00:00");
        assert_eq!(UTC.add(at("2024-02-29") + 0.25, Month, 0), at("2024-02-29") + 0.25);
        assert_eq!(UTC.between(at("2020-01-31"), at("2021-03-01 05:06:07"), &[Hour, Day, Month, Year]), [(Year, 1), (Month, 1), (Day, 1), (Hour, 5)]);
        assert_eq!(UTC.between(at("2021-03-01"), at("2020-12-30"), &[Month, Day]), [(Month, -2), (Day, -2)]);
        assert_eq!((UTC.count(at("2024-01-01"), at("2025-01-01"), Day), UTC.count(at("2024-05-05 23:00:00"), at("2024-05-06 01:00:00"), Day)), (366, 0));
        let time = at("2024-05-15 13:14:15");
        for (unit, begin) in [(Year, "2024-01-01 00:00:00"), (Quarter, "2024-04-01 00:00:00"), (Month, "2024-05-01 00:00:00"), (WeekOfYear, "2024-05-12 00:00:00"), (Day, "2024-05-15 00:00:00"), (Hour, "2024-05-15 13:00:00")] {
            assert_eq!(said(UTC.start(time, unit)), begin);
        }
        assert_eq!((UTC.range(time, Day, Month), UTC.range(time, Day, Year), UTC.range(time, Month, Year), UTC.range(time, Hour, Day), UTC.range(time, WeekOfMonth, Month), UTC.range(time, Year, Day)), (Some((1, 31)), Some((1, 366)), Some((1, 12)), Some((0, 24)), Some((1, 5)), None));
        assert_eq!((UTC.place(time, Day, Year), UTC.place(time, Month, Year), UTC.place(time, Hour, Day), UTC.place(time, WeekOfYear, Year)), (Some(136), Some(5), Some(14), Some(20)));
    }
    #[test]
    fn weeks_are_by_the_rules() {
        // These are in the standard, or were asked of `date`.
        for (day, year, week, weekday) in [("2005-01-01", 2004, 53, 7), ("2005-01-02", 2004, 53, 1), ("2007-01-01", 2007, 1, 2), ("2008-12-29", 2009, 1, 2), ("2010-01-03", 2009, 53, 1), ("2024-12-31", 2025, 1, 3)] {
            let time = at(day);
            assert_eq!((ISO.part(time, WeekYear), ISO.part(time, WeekOfYear), ISO.part(time, Weekday)), (year, week, weekday), "{day}");
            assert_eq!(ISO.of_week(year, week, weekday), date(ISO.day(time)));
        }
        assert_eq!((UTC.part(at("2024-12-31"), WeekOfYear), UTC.part(at("2024-12-28"), WeekOfYear), UTC.part(at("2024-06-30"), WeekOfMonth)), (1, 52, 6));
        assert_eq!((UTC.of_ordinal(2024, 11, 5, 4), UTC.of_ordinal(2024, 5, 2, -1)), ((2024, 11, 28), (2024, 5, 27)));
    }
    #[test]
    fn dates_are_written_and_read() {
        let time = at("2024-02-09 00:05:09") + 0.123;
        let east = Rules { ahead: 3 * 3600, ..UTC };
        for (pattern, wanted) in [
            ("EEEE, MMMM d, y 'at' h:mm a", "Friday, February 9, 2024 at 12:05 AM"), ("EEE dd MMM yy", "Fri 09 Feb 24"), ("yyyyMMdd'T'HHmmss.SSS", "20240209T000509.123"),
            ("D w Q QQQ G", "40 6 1 Q1 AD"), ("''yy''", "'24'"), ("ZZZZZ Z z XXX", "Z +0000 GMT Z"), ("MMMMM", "F"),
        ] {
            assert_eq!(UTC.write(time, pattern), wanted);
        }
        assert_eq!(east.write(time, "HH ZZZZZ Z z X xxx ZZZZ"), "03 +03:00 +0300 GMT+3 +03 +03:00 GMT+03:00");
        for (text, pattern) in [("2024-02-09T03:05:09.123+03:00", "yyyy-MM-dd'T'HH:mm:ss.SSSXXX"), ("Friday, 9 february 2024 12:05:09.123 am", "EEEE, d MMMM yyyy h:mm:ss.SSS a"), ("20240209000509123", "yyyyMMddHHmmssSSS"), ("9 Feb 24 00:05:09.123 GMT", "d MMM yy H:m:s.SSS z")] {
            let (found, rest) = UTC.read(text, pattern, false).unwrap_or_else(|| panic!("{text}"));
            assert!((found - time).abs() < 1e-6 && rest.is_empty(), "{text} {found} {rest}");
        }
        for (text, pattern) in [("2023-02-29", "yyyy-MM-dd"), ("wolf", "yyyy"), ("12:61", "HH:mm"), ("1/2", "d-M"), ("13 PM", "h a")] {
            assert_eq!(UTC.read(text, pattern, false), None, "{text}");
        }
        assert_eq!(UTC.read("2023-02-29", "yyyy-MM-dd", true), Some((at("2023-03-01"), "")));
        assert_eq!((read_zone("GMT+5:30x"), read_zone("-0800"), read_zone("wolf"), read_zone("Z")), (Some((19800, "x")), Some((-28800, "")), None, Some((0, ""))));
        for hard in ["", "é", "+", "-:", "9999999999999999999999", "+1:é"] {
            for pattern in ["yyyy", "Z", "MMM", "''", "HHmmss", "é", "y-", "S"] {
                let _ = (UTC.read(hard, pattern, true), UTC.read(hard, pattern, false));
            }
        }
        for far in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e300, -1e300] {
            let _ = (UTC.write(far, "yyyy-MM-dd w W F HH:mm:ss.SSSS"), UTC.add(far, Month, i64::MAX), UTC.start(far, WeekOfYear), UTC.between(far, 0., &[Year, Month, Day, Nano]));
        }
    }
}
