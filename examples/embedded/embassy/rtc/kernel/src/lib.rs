//! The calendar of embassy's `stm32f4/src/bin/rtc.rs`, as an h5i-app kernel.
//!
//! The original sets the RTC to `date(2020, 5, 15).at(10, 30, 15, 0)`,
//! unwrapping the result, then prints what it reads every second. Here:
//!
//! - `date` builds a time only if it is a real one in the RTC's range
//!   (2000-01-01 00:00:00 to 2099-12-31 23:59:59, Gregorian), so `set` is
//!   never handed an impossible date;
//! - `tick` is the next second, the way the RTC counts. The firmware checks
//!   each reading against `tick` of the previous one;
//! - `weekday` gives the day of the week the RTC must be set with;
//! - `format` renders `YYYY-MM-DD hh:mm:ss`.
//!
//! `proofs/` proves that `date` accepts exactly the valid times, that `tick`
//! keeps a time valid and adds exactly one second to its count of seconds
//! since 2000-01-01 (wrapping after 2099), that `weekday` agrees with that
//! count (2000-01-01 was a Saturday), and that `format` writes the decimal
//! digits of each field.

#![no_std]

pub const MIN_YEAR: u16 = 2000;
pub const MAX_YEAR: u16 = 2099;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The time the original sets.
pub const START: DateTime = DateTime {
    year: 2020,
    month: 5,
    day: 15,
    hour: 10,
    minute: 30,
    second: 15,
};

/// Gregorian leap years.
pub fn is_leap(year: u16) -> bool {
    if year % 400 == 0 {
        true
    } else if year % 100 == 0 {
        false
    } else {
        year % 4 == 0
    }
}

/// Days in `month` (1-12) of `year`; 0 for any other month.
pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// A real time the RTC can hold.
pub fn valid(t: &DateTime) -> bool {
    t.year >= MIN_YEAR
        && t.year <= MAX_YEAR
        && t.month >= 1
        && t.month <= 12
        && t.day >= 1
        && t.day <= days_in_month(t.year, t.month)
        && t.hour < 24
        && t.minute < 60
        && t.second < 60
}

/// The time, if it is a valid one.
pub fn date(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<DateTime> {
    let t = DateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    };
    if valid(&t) { Some(t) } else { None }
}

/// One second later. After 2099-12-31 23:59:59 the RTC's two-digit year
/// wraps to 2000.
pub fn tick(t: &DateTime) -> DateTime {
    if t.second < 59 {
        return DateTime {
            second: t.second + 1,
            ..*t
        };
    }
    if t.minute < 59 {
        return DateTime {
            minute: t.minute + 1,
            second: 0,
            ..*t
        };
    }
    if t.hour < 23 {
        return DateTime {
            hour: t.hour + 1,
            minute: 0,
            second: 0,
            ..*t
        };
    }
    if t.day < days_in_month(t.year, t.month) {
        return DateTime {
            day: t.day + 1,
            hour: 0,
            minute: 0,
            second: 0,
            ..*t
        };
    }
    if t.month < 12 {
        return DateTime {
            month: t.month + 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            ..*t
        };
    }
    if t.year < MAX_YEAR {
        return DateTime {
            year: t.year + 1,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };
    }
    DateTime {
        year: MIN_YEAR,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
    }
}

/// Sakamoto's month offsets.
const WEEKDAY_OFFSETS: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];

/// The day of the week, 1 = Monday to 7 = Sunday (ISO 8601), which the RTC
/// is set with; 0 for an invalid month or year 0.
pub fn weekday(t: &DateTime) -> u8 {
    if t.month < 1 || t.month > 12 || t.year == 0 {
        return 0;
    }
    let y = if t.month < 3 {
        t.year as u32 - 1
    } else {
        t.year as u32
    };
    // Sakamoto: 0 = Sunday.
    let s =
        (y + y / 4 - y / 100 + y / 400 + WEEKDAY_OFFSETS[(t.month - 1) as usize] + t.day as u32)
            % 7;
    if s == 0 { 7 } else { s as u8 }
}

/// The ASCII digit of `d % 10`.
pub fn digit(d: u16) -> u8 {
    b'0' + (d % 10) as u8
}

/// `YYYY-MM-DD hh:mm:ss`.
pub fn format(t: &DateTime) -> [u8; 19] {
    let y = t.year;
    let mo = t.month as u16;
    let d = t.day as u16;
    let h = t.hour as u16;
    let mi = t.minute as u16;
    let s = t.second as u16;
    [
        digit(y / 1000),
        digit(y / 100),
        digit(y / 10),
        digit(y),
        b'-',
        digit(mo / 10),
        digit(mo),
        b'-',
        digit(d / 10),
        digit(d),
        b' ',
        digit(h / 10),
        digit(h),
        b':',
        digit(mi / 10),
        digit(mi),
        b':',
        digit(s / 10),
        digit(s),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start() {
        assert_eq!(date(2020, 5, 15, 10, 30, 15), Some(START));
        assert_eq!(&format(&START), b"2020-05-15 10:30:15");
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday(&START), 5); // a Friday
        assert_eq!(weekday(&date(2000, 1, 1, 0, 0, 0).unwrap()), 6);
        assert_eq!(weekday(&date(2024, 2, 29, 0, 0, 0).unwrap()), 4);
        assert_eq!(weekday(&date(2099, 12, 31, 0, 0, 0).unwrap()), 4);
        assert_eq!(weekday(&date(2026, 12, 13, 0, 0, 0).unwrap()), 7);
    }

    #[test]
    fn refusals() {
        assert_eq!(date(2021, 2, 29, 0, 0, 0), None);
        assert!(date(2024, 2, 29, 0, 0, 0).is_some());
        assert!(date(2000, 2, 29, 0, 0, 0).is_some());
        assert_eq!(date(2020, 4, 31, 0, 0, 0), None);
        assert_eq!(date(2020, 13, 1, 0, 0, 0), None);
        assert_eq!(date(1999, 12, 31, 0, 0, 0), None);
        assert_eq!(date(2020, 1, 1, 24, 0, 0), None);
    }

    #[test]
    fn rollovers() {
        let t = date(2024, 2, 28, 23, 59, 59).unwrap();
        assert_eq!(tick(&t), date(2024, 2, 29, 0, 0, 0).unwrap());
        let t = date(2023, 2, 28, 23, 59, 59).unwrap();
        assert_eq!(tick(&t), date(2023, 3, 1, 0, 0, 0).unwrap());
        let t = date(2020, 12, 31, 23, 59, 59).unwrap();
        assert_eq!(tick(&t), date(2021, 1, 1, 0, 0, 0).unwrap());
        let t = date(2099, 12, 31, 23, 59, 59).unwrap();
        assert_eq!(tick(&t), date(2000, 1, 1, 0, 0, 0).unwrap());
    }
}
