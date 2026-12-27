//! Calendar dates for `time` and `local_time` (ADR-0433).

/// What such seconds are on a calendar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Date {
    pub year: u64,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 0 Monday to 6 Sunday.
    pub weekday: u8,
}

impl Date {
    pub fn at(seconds: u64) -> Self {
        let (days, rest) = (seconds / 86_400, seconds % 86_400);
        // Years counted from March end with the leap day. Day 0 is
        // 0000-03-01; 400 years are 146,097 days.
        let z = days + 719_468;
        let doe = z % 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let m = (5 * doy + 2) / 153;
        let month = if m < 10 { m + 3 } else { m - 9 };
        Self {
            year: yoe + z / 146_097 * 400 + u64::from(month <= 2),
            month: month as u8,
            day: (doy - (153 * m + 2) / 5) as u8 + 1,
            hour: (rest / 3600) as u8,
            minute: (rest / 60 % 60) as u8,
            second: (rest % 60) as u8,
            weekday: ((days + 3) % 7) as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Date;

    #[test]
    fn known_moments() {
        for (seconds, want) in [
            (0, (1970, 1, 1, 0, 0, 0, 3)),
            (951_782_400, (2000, 2, 29, 0, 0, 0, 1)),
            (1_234_567_890, (2009, 2, 13, 23, 31, 30, 4)),
            (4_107_542_399, (2100, 2, 28, 23, 59, 59, 6)),
            (4_107_542_400, (2100, 3, 1, 0, 0, 0, 0)),
        ] {
            let d = Date::at(seconds);
            assert_eq!((d.year, d.month, d.day, d.hour, d.minute, d.second, d.weekday), want);
        }
    }
}
