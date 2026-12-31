//! Wall-clock time (ADR-0433): the PC's real-time clock registers read
//! safely, and seconds since 1970 to a calendar date and back. Pure: the
//! kernel gives a function that reads one register.

/// The real-time clock's registers (Intel ICH9 datasheet, section 13.6.2).
const SECONDS: u8 = 0;
const MINUTES: u8 = 2;
const HOURS: u8 = 4;
const DAY: u8 = 7;
const MONTH: u8 = 8;
const YEAR: u8 = 9;
const STATUS_A: u8 = 10;
const STATUS_B: u8 = 11;
const STATUS_D: u8 = 13;
/// An update is in progress: the time may change under the reader.
const UPDATING: u8 = 0x80;
const HOURS_24: u8 = 0x02;
const BINARY: u8 = 0x04;
/// With twelve-hour time, set in the hours after noon.
const PM: u8 = 0x80;
/// The battery held: the time is not what the chip woke up with.
const VALID: u8 = 0x80;
/// Reads of STATUS_A before a clock that never settles is given up. An
/// update takes at most 2 ms and a port read about a microsecond.
const PATIENCE: usize = 20_000;

/// The farthest a time zone lies from UTC, in minutes.
pub const MAX_ZONE: i16 = 14 * 60;
const DAY_SECONDS: u64 = 86_400;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Civil {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

const fn leap(year: u64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

const fn month_days(year: u64, month: u8) -> u8 {
    match month {
        2 => 28 + leap(year) as u8,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to the first of `month`. Years are counted from
/// March, which puts the leap day at the end of one.
const fn days_before(year: u64, month: u8) -> u64 {
    let (y, m) = if month > 2 { (year, month as u64 - 3) } else { (year - 1, month as u64 + 9) };
    y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 - 719_468
}

impl Civil {
    /// None for a time that does not exist, or before 1970.
    pub fn unix(self) -> Option<u64> {
        let year = u64::from(self.year);
        let exists = year >= 1970 && (1..=12).contains(&self.month)
            && self.day >= 1 && self.day <= month_days(year, self.month)
            && self.hour < 24 && self.minute < 60 && self.second < 60;
        exists.then(|| {
            let days = days_before(year, self.month) + u64::from(self.day) - 1;
            days * DAY_SECONDS + u64::from(self.hour) * 3600 + u64::from(self.minute) * 60 + u64::from(self.second)
        })
    }

    /// `unix` seconds after 1970 began in UTC, in the years this can hold.
    pub fn at(unix: u64) -> Option<Self> {
        let days = unix / DAY_SECONDS;
        // 400 years are 146,097 days: this is right, or a year or two early.
        let mut year = (1970 + days * 400 / 146_097).saturating_sub(1).max(1970);
        while days_before(year + 1, 1) <= days {
            year += 1;
        }
        let month = (1..=12).rev().find(|&m| days_before(year, m) <= days)?;
        let rest = unix % DAY_SECONDS;
        Some(Self {
            year: year.try_into().ok()?,
            month,
            day: (days - days_before(year, month)) as u8 + 1,
            hour: (rest / 3600) as u8,
            minute: (rest / 60 % 60) as u8,
            second: (rest % 60) as u8,
        })
    }

    /// The time as a clock shows it, `19:05`, or `7:05 PM` for who counts to
    /// twelve twice, and its length.
    pub fn clock(self, half: bool) -> ([u8; 8], usize) {
        let two = |v: u8| [b'0' + v / 10 % 10, b'0' + v % 10];
        let hour = if half { (self.hour + 11) % 12 + 1 } else { self.hour };
        let ([a, b], [c, d]) = (two(hour), two(self.minute));
        let all = [a, b, b':', c, d, b' ', if self.hour < 12 { b'A' } else { b'P' }, b'M'];
        match (half, hour) {
            (false, _) => (all, 5),
            (true, 10..) => (all, 8),
            (true, _) => ([b, b':', c, d, b' ', all[6], b'M', 0], 7),
        }
    }

    /// `2026-12-27 19:05:09`, the first `out.len()` bytes of it.
    pub fn text(self, out: &mut [u8]) {
        let two = |v: u8| [b'0' + v / 10 % 10, b'0' + v % 10];
        let ([a, b], [c, d]) = (two((self.year / 100) as u8), two((self.year % 100) as u8));
        let ([e, f], [g, h]) = (two(self.month), two(self.day));
        let ([i, j], [k, l], [m, n]) = (two(self.hour), two(self.minute), two(self.second));
        let all = [a, b, c, d, b'-', e, f, b'-', g, h, b' ', i, j, b':', k, l, b':', m, n];
        for (to, from) in out.iter_mut().zip(all) {
            *to = from;
        }
    }
}

/// The day of the week, Monday first.
pub const fn weekday(unix: u64) -> usize {
    // 1970 began on a Thursday.
    ((unix / DAY_SECONDS + 3) % 7) as usize
}

pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// `unix` as clocks `zone` minutes east of UTC show it.
pub const fn local(unix: u64, zone: i16) -> u64 {
    unix.saturating_add_signed(zone as i64 * 60)
}

/// `+03:00`.
pub fn zone_text(zone: i16) -> [u8; 6] {
    let minutes = zone.unsigned_abs();
    let two = |v: u16| [b'0' + (v / 10 % 10) as u8, b'0' + (v % 10) as u8];
    let ([a, b], [c, d]) = (two(minutes / 60), two(minutes % 60));
    [if zone < 0 { b'-' } else { b'+' }, a, b, b':', c, d]
}

/// `+03:00` read back; None for anything else or a zone nobody lives in.
pub fn parse_zone(text: &[u8]) -> Option<i16> {
    let &[sign @ (b'+' | b'-'), a, b, b':', c, d] = text else { return None };
    if ![a, b, c, d].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let two = |a: u8, b: u8| i16::from(a - b'0') * 10 + i16::from(b - b'0');
    let (hours, minutes) = (two(a, b), two(c, d));
    let zone = hours * 60 + minutes;
    (minutes < 60 && zone <= MAX_ZONE).then_some(if sign == b'-' { -zone } else { zone })
}

/// The time of day kept between two readings of the chip by counting
/// 100 Hz ticks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Wall {
    /// The time at tick 0, in hundredths of a second; 0 for no clock.
    base: u64,
}

impl Wall {
    pub const HZ: u64 = 100;

    /// The clock whose base `base` gave.
    pub const fn with(base: u64) -> Self {
        Self { base }
    }
    pub const fn base(self) -> u64 {
        self.base
    }

    /// The chip said `unix` at `ticks`. It says whole seconds, so counting
    /// on is kept while the two are within a second: time then never steps
    /// back for that alone.
    pub fn follow(&mut self, unix: u64, ticks: u64) {
        if self.now(ticks).is_none_or(|now| now.abs_diff(unix) > 1) {
            self.base = (unix * Self::HZ).saturating_sub(ticks);
        }
    }

    pub fn now(self, ticks: u64) -> Option<u64> {
        self.hundredths(ticks).map(|now| now / Self::HZ)
    }
    /// The same in hundredths of a second.
    pub fn hundredths(self, ticks: u64) -> Option<u64> {
        (self.base != 0).then(|| self.base.saturating_add(ticks))
    }
}

/// The registers' time: BCD or binary, twelve or twenty-four hours. The
/// century is this one; where a PC keeps it differs. None for registers
/// that hold no time.
fn decode([second, minute, hour, day, month, year]: [u8; 6], mode: u8) -> Option<Civil> {
    let value = |raw: u8| {
        if mode & BINARY != 0 {
            Some(raw)
        } else {
            (raw & 15 < 10 && raw >> 4 < 10).then_some((raw >> 4) * 10 + (raw & 15))
        }
    };
    let hour = if mode & HOURS_24 != 0 {
        value(hour)?
    } else {
        // Twelve is the first hour of each half.
        let clock = value(hour & !PM).filter(|h| (1..=12).contains(h))?;
        clock % 12 + if hour & PM != 0 { 12 } else { 0 }
    };
    let civil = Civil {
        year: 2000 + u16::from(value(year).filter(|&y| y < 100)?),
        month: value(month)?,
        day: value(day)?,
        hour,
        minute: value(minute)?,
        second: value(second)?,
    };
    civil.unix().map(|_| civil)
}

/// The clock's time in seconds since 1970, taken as UTC. Read between two
/// updates, twice, until both agree: a value half changed is never used.
pub fn read(mut register: impl FnMut(u8) -> u8) -> Option<u64> {
    // An absent chip reads as all ones.
    if register(STATUS_D) & VALID == 0 || register(STATUS_B) == 0xff {
        return None;
    }
    let mut before = None;
    for _ in 0..4 {
        (0..PATIENCE).find(|_| register(STATUS_A) & UPDATING == 0)?;
        let raw = [SECONDS, MINUTES, HOURS, DAY, MONTH, YEAR].map(&mut register);
        if before == Some(raw) {
            return decode(raw, register(STATUS_B))?.unix();
        }
        before = Some(raw);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_counts_to_twelve_or_to_twenty_four() {
        let at = |hour, half| {
            let (text, len) = Civil { year: 2026, month: 1, day: 1, hour, minute: 5, second: 0 }.clock(half);
            String::from_utf8(text[..len].to_vec()).unwrap()
        };
        assert_eq!([0, 9, 12, 22].map(|hour| at(hour, false)), ["00:05", "09:05", "12:05", "22:05"]);
        assert_eq!([0, 9, 12, 13, 22].map(|hour| at(hour, true)), ["12:05 AM", "9:05 AM", "12:05 PM", "1:05 PM", "10:05 PM"]);
    }

    const fn civil(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Civil {
        Civil { year, month, day, hour, minute, second }
    }

    #[test]
    fn known_moments_go_both_ways() {
        for (unix, at, day) in [
            (0, civil(1970, 1, 1, 0, 0, 0), "Thu"),
            (951_782_400, civil(2000, 2, 29, 0, 0, 0), "Tue"),
            (1_000_000_000, civil(2001, 9, 9, 1, 46, 40), "Sun"),
            (1_234_567_890, civil(2009, 2, 13, 23, 31, 30), "Fri"),
            (2_147_483_648, civil(2038, 1, 19, 3, 14, 8), "Tue"),
            (4_107_542_399, civil(2100, 2, 28, 23, 59, 59), "Sun"),
            (4_107_542_400, civil(2100, 3, 1, 0, 0, 0), "Mon"),
        ] {
            assert_eq!((at.unix(), Civil::at(unix)), (Some(unix), Some(at)));
            assert_eq!(WEEKDAYS[weekday(unix)], day);
        }
    }

    #[test]
    fn every_day_for_four_centuries_follows_the_one_before() {
        let mut want = civil(1970, 1, 1, 12, 0, 0);
        for day in 0..400 * 366 {
            let unix = day * DAY_SECONDS + 43_200;
            assert_eq!(Civil::at(unix), Some(want));
            assert_eq!(want.unix(), Some(unix));
            want.day += 1;
            if want.day > month_days(want.year.into(), want.month) {
                (want.day, want.month) = (1, want.month + 1);
            }
            if want.month > 12 {
                (want.month, want.year) = (1, want.year + 1);
            }
        }
        assert_eq!(Civil::at(u64::MAX), None);
    }

    #[test]
    fn times_that_do_not_exist_are_refused() {
        for bad in [civil(1969, 12, 31, 0, 0, 0), civil(2026, 0, 1, 0, 0, 0), civil(2026, 13, 1, 0, 0, 0), civil(2026, 2, 29, 0, 0, 0),
            civil(2100, 2, 29, 0, 0, 0), civil(2026, 4, 31, 0, 0, 0), civil(2026, 1, 0, 0, 0, 0), civil(2026, 1, 1, 24, 0, 0),
            civil(2026, 1, 1, 0, 60, 0), civil(2026, 1, 1, 0, 0, 60)] {
            assert_eq!(bad.unix(), None, "{bad:?}");
        }
    }

    fn chip(raw: [u8; 6], mode: u8) -> impl FnMut(u8) -> u8 {
        move |register| match register {
            SECONDS => raw[0], MINUTES => raw[1], HOURS => raw[2], DAY => raw[3], MONTH => raw[4], YEAR => raw[5],
            STATUS_A => 0x26, STATUS_B => mode, STATUS_D => VALID,
            other => panic!("register {other}"),
        }
    }

    #[test]
    fn the_registers_are_read_in_each_of_their_forms() {
        let want = civil(2026, 12, 27, 19, 5, 9).unix();
        assert_eq!(read(chip([0x09, 0x05, 0x19, 0x27, 0x12, 0x26], HOURS_24)), want);
        assert_eq!(read(chip([9, 5, 19, 27, 12, 26], HOURS_24 | BINARY)), want);
        assert_eq!(read(chip([0x09, 0x05, 0x07 | PM, 0x27, 0x12, 0x26], 0)), want);
        assert_eq!(read(chip([9, 5, 7 | PM, 27, 12, 26], BINARY)), want);
        // Midnight and noon on a twelve-hour clock.
        assert_eq!(read(chip([0, 0, 0x12, 0x27, 0x12, 0x26], 0)), civil(2026, 12, 27, 0, 0, 0).unix());
        assert_eq!(read(chip([0, 0, 0x12 | PM, 0x27, 0x12, 0x26], 0)), civil(2026, 12, 27, 12, 0, 0).unix());
        // Not a time: a bad digit, a thirteenth hour, the 31st of April.
        for raw in [[0x0a, 0, 0, 1, 1, 0], [0, 0, 0, 0x31, 4, 0x26], [0, 0, 0x25, 1, 1, 0]] {
            assert_eq!(read(chip(raw, HOURS_24)), None);
        }
        assert_eq!(read(chip([0, 0, 0x13, 1, 1, 0], 0)), None);
    }

    #[test]
    fn a_time_changing_under_the_reader_is_not_used() {
        // From 19:59:59 to 20:00:00 between the seconds and the minutes.
        let mut reads = 0;
        let got = read(|register| {
            reads += 1;
            let new = reads > 4;
            match register {
                SECONDS => if new { 0 } else { 0x59 },
                MINUTES => if new { 0 } else { 0x59 },
                HOURS => if new { 0x20 } else { 0x19 },
                other => chip([0, 0, 0, 0x27, 0x12, 0x26], HOURS_24)(other),
            }
        });
        assert_eq!(got, civil(2026, 12, 27, 20, 0, 0).unix());
        // It waits for an update to end, but not for ever.
        let mut busy = 1000;
        let mut clock = chip([0, 0, 0, 1, 1, 0x26], HOURS_24);
        assert!(read(|r| if r == STATUS_A && busy > 0 { busy -= 1; UPDATING } else { clock(r) }).is_some());
        assert_eq!(read(|r| if r == STATUS_A { UPDATING } else { clock(r) }), None);
        // No chip, and one whose battery is flat.
        assert_eq!(read(|_| 0xff), None);
        assert_eq!(read(|r| if r == STATUS_D { 0 } else { clock(r) }), None);
        // One that never gives the same time twice.
        let mut n = 0;
        assert_eq!(read(|r| if r == SECONDS { n = (n + 1) % 10; n } else { clock(r) }), None);
    }

    #[test]
    fn counting_goes_on_between_readings() {
        let mut wall = Wall::default();
        assert_eq!(wall.now(500), None);
        wall.follow(1_800_000_000, 250);
        assert_eq!((wall.now(250), wall.now(349), wall.now(350)), (Some(1_800_000_000), Some(1_800_000_000), Some(1_800_000_001)));
        // The chip was read 0.99 s into its second: no step back.
        let before = wall;
        wall.follow(1_800_000_009, 1250);
        wall.follow(1_800_000_011, 1250);
        assert_eq!(wall, before);
        // Ticks were lost, or the chip was set: follow it.
        wall.follow(1_800_000_012, 1250);
        assert_eq!(wall.now(1250), Some(1_800_000_012));
        assert_eq!(Wall::with(wall.base()), wall);
        assert_eq!(wall.hundredths(51).unwrap(), wall.hundredths(50).unwrap() + 1);
        assert_eq!(wall.hundredths(51).map(|now| now / 100), wall.now(51));
        assert_eq!(Wall::default().hundredths(51), None);
    }

    #[test]
    fn zones_and_text() {
        for (zone, text) in [(0, b"+00:00"), (180, b"+03:00"), (-570, b"-09:30"), (845 - 5, b"+14:00")] {
            assert_eq!(&zone_text(zone), text);
            assert_eq!(parse_zone(text), Some(zone));
        }
        for bad in [&b"03:00"[..], b"+3:00", b"+14:30", b"+03:60", b"+aa:00", b"+03:000", b""] {
            assert_eq!(parse_zone(bad), None);
        }
        assert_eq!(local(3600, -60), 0);
        assert_eq!(local(0, -60), 0, "nothing before 1970");
        let mut out = [0; 16];
        civil(2026, 12, 27, 9, 5, 3).text(&mut out);
        assert_eq!(&out, b"2026-12-27 09:05");
        let mut out = [0; 19];
        civil(2026, 1, 2, 19, 5, 3).text(&mut out);
        assert_eq!(&out, b"2026-01-02 19:05:03");
    }
}
