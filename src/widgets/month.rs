//! Calendar and clock arithmetic for the month and analog clock widgets, and the
//! Windows locale settings they follow.

use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK, LOCALE_ITIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PCWSTR;

const MONTHS: [&str; 12] = [
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
    "DECEMBER",
];
const INITIALS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];

/// First day of the week: 0 = Monday .. 6 = Sunday, the numbering Windows uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FirstDay(pub u8);

impl FirstDay {
    #[cfg(test)]
    pub const MONDAY: FirstDay = FirstDay(0);
    #[cfg(test)]
    pub const SUNDAY: FirstDay = FirstDay(6);

    pub fn from_windows(value: u32) -> FirstDay {
        FirstDay((value % 7) as u8)
    }

    fn index(self) -> usize {
        usize::from(self.0 % 7)
    }
}

fn leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 = Monday .. 6 = Sunday. 1970-01-01 was a Thursday.
fn weekday_from_days(days: i64) -> u8 {
    ((days.rem_euclid(7) + 3) % 7) as u8
}

/// The month laid out in weeks of seven columns starting at `first`; `None` is
/// a blank cell before the 1st or after the last day.
pub fn weeks(year: i32, month: u8, first: FirstDay) -> Vec<[Option<u8>; 7]> {
    if !(1..=12).contains(&month) {
        return Vec::new();
    }
    let start = i32::from(weekday_from_days(days_from_civil(year, month, 1)));
    let lead = (start - i32::from(first.0 % 7)).rem_euclid(7) as usize;
    let count = usize::from(days_in_month(year, month));
    let cells = lead + count;
    (0..cells.div_ceil(7))
        .map(|row| {
            std::array::from_fn(|col| {
                let i = row * 7 + col;
                (lead..cells).contains(&i).then(|| (i - lead + 1) as u8)
            })
        })
        .collect()
}

/// Single-letter weekday headings in column order, e.g. M T W T F S S.
pub fn initials(first: FirstDay) -> [&'static str; 7] {
    std::array::from_fn(|i| INITIALS[(first.index() + i) % 7])
}

/// Whether each column is a weekend day (Saturday or Sunday).
pub fn weekend(first: FirstDay) -> [bool; 7] {
    std::array::from_fn(|i| matches!((first.index() + i) % 7, 5 | 6))
}

/// English month name in capitals, e.g. "DECEMBER"; empty for an invalid month.
pub fn month_name(month: u8) -> &'static str {
    MONTHS
        .get(usize::from(month.wrapping_sub(1)))
        .copied()
        .unwrap_or("")
}

/// Everything the month widget draws for one month.
#[derive(Clone, PartialEq, Debug)]
pub struct Month {
    pub year: i32,
    pub month: u8,
    /// English month name in capitals, e.g. "DECEMBER".
    pub title: &'static str,
    /// Weekday headings in column order.
    pub weekdays: [&'static str; 7],
    /// Weekend columns, in column order.
    pub weekend: [bool; 7],
    /// Weeks of the month; `None` is a blank cell.
    pub weeks: Vec<[Option<u8>; 7]>,
}

impl Month {
    pub fn new(year: i32, month: u8, first: FirstDay) -> Month {
        Month {
            year,
            month,
            title: month_name(month),
            weekdays: initials(first),
            weekend: weekend(first),
            weeks: weeks(year, month, first),
        }
    }
}

/// Angles in degrees clockwise from twelve o'clock: (hour hand, minute hand).
/// The hour hand moves with the minutes.
pub fn hand_angles(hour: u8, minute: u8) -> (f32, f32) {
    let minutes = minute % 60;
    let hours = f32::from(hour % 12) + f32::from(minutes) / 60.0;
    (hours * 30.0, f32::from(minutes) * 6.0)
}

/// Local wall-clock time from Windows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LocalTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

pub fn local_now() -> LocalTime {
    // SAFETY: GetLocalTime fills the struct and cannot fail.
    let t = unsafe { GetLocalTime() };
    LocalTime {
        year: i32::from(t.wYear),
        month: t.wMonth as u8,
        day: t.wDay as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
    }
}

fn locale_int(kind: u32) -> Option<u32> {
    let mut buf = [0u16; 16];
    // SAFETY: the buffer is valid for writes; a null locale name means the user's locale.
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut buf)) };
    if n <= 0 {
        return None;
    }
    let len = (n as usize).saturating_sub(1).min(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().parse().ok()
}

/// First day of the week in the user's Windows locale.
pub fn first_day() -> FirstDay {
    FirstDay::from_windows(locale_int(LOCALE_IFIRSTDAYOFWEEK).unwrap_or(0))
}

/// Whether the user's Windows locale writes time as 24-hour.
pub fn hour24() -> bool {
    locale_int(LOCALE_ITIME).unwrap_or(0) == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(month: &Month) -> Vec<u8> {
        month.weeks.iter().flatten().flatten().copied().collect()
    }

    #[test]
    fn february_in_leap_years() {
        // (year, days, rows when weeks start on Monday, rows when they start on Sunday)
        let cases = [
            (2024, 29, 5, 5),
            (2025, 28, 5, 5),
            (2000, 29, 5, 5),
            (1900, 28, 5, 5),
            (2100, 28, 4, 5),
            (2400, 29, 5, 5),
        ];
        for (year, len, mon_rows, sun_rows) in cases {
            for (first, rows) in [(FirstDay::MONDAY, mon_rows), (FirstDay::SUNDAY, sun_rows)] {
                let m = Month::new(year, 2, first);
                assert_eq!(days(&m), (1..=len).collect::<Vec<u8>>(), "February {year}");
                assert!(m.weeks.iter().all(|w| w.len() == 7));
                assert_eq!(m.weeks.len(), rows, "February {year} starting {first:?}");
            }
        }
        // 1 February 2024 was a Thursday.
        let m = Month::new(2024, 2, FirstDay::MONDAY);
        assert_eq!(
            m.weeks[0],
            [None, None, None, Some(1), Some(2), Some(3), Some(4)]
        );
        assert_eq!(
            m.weeks[4],
            [Some(26), Some(27), Some(28), Some(29), None, None, None]
        );
        let m = Month::new(2024, 2, FirstDay::SUNDAY);
        assert_eq!(
            m.weeks[0],
            [None, None, None, None, Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            m.weeks[4],
            [Some(25), Some(26), Some(27), Some(28), Some(29), None, None]
        );
    }

    #[test]
    fn weeks_start_on_sunday_and_on_monday() {
        // December 2026 starts on a Tuesday and has 31 days.
        let mon = Month::new(2026, 12, FirstDay::MONDAY);
        assert_eq!(mon.title, "DECEMBER");
        assert_eq!(mon.weekdays, ["M", "T", "W", "T", "F", "S", "S"]);
        assert_eq!(mon.weekend, [false, false, false, false, false, true, true]);
        assert_eq!(mon.weeks.len(), 5);
        assert_eq!(
            mon.weeks[0],
            [None, Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)]
        );
        assert_eq!(
            mon.weeks[4],
            [Some(28), Some(29), Some(30), Some(31), None, None, None]
        );
        assert_eq!(days(&mon), (1..=31).collect::<Vec<u8>>());
        assert_eq!(
            mon,
            Month {
                year: 2026,
                month: 12,
                title: month_name(12),
                weekdays: initials(FirstDay::MONDAY),
                weekend: weekend(FirstDay::MONDAY),
                weeks: weeks(2026, 12, FirstDay::MONDAY),
            }
        );

        let sun = Month::new(2026, 12, FirstDay::SUNDAY);
        assert_eq!(sun.weekdays, ["S", "M", "T", "W", "T", "F", "S"]);
        assert_eq!(sun.weekend, [true, false, false, false, false, false, true]);
        assert_eq!(sun.weeks.len(), 5);
        assert_eq!(
            sun.weeks[0],
            [None, None, Some(1), Some(2), Some(3), Some(4), Some(5)]
        );
        assert_eq!(
            sun.weeks[4],
            [Some(27), Some(28), Some(29), Some(30), Some(31), None, None]
        );
        assert_eq!(days(&sun), (1..=31).collect::<Vec<u8>>());

        // March 2026 starts on a Sunday: six Monday-first rows, five Sunday-first.
        let m = Month::new(2026, 3, FirstDay::MONDAY);
        assert_eq!(m.weeks.len(), 6);
        assert_eq!(m.weeks[0], [None, None, None, None, None, None, Some(1)]);
        assert_eq!(
            m.weeks[5],
            [Some(30), Some(31), None, None, None, None, None]
        );
        assert_eq!(Month::new(2026, 3, FirstDay::SUNDAY).weeks.len(), 5);
    }

    #[test]
    fn year_change_december_to_january() {
        assert_eq!(
            days_from_civil(2027, 1, 1) - days_from_civil(2026, 12, 31),
            1
        );
        assert_eq!(weekday_from_days(days_from_civil(2026, 12, 31)), 3); // Thursday
        assert_eq!(weekday_from_days(days_from_civil(2027, 1, 1)), 4); // Friday

        // 1 January 2027 is a Friday: five Monday-first rows, six Sunday-first rows.
        let mon = Month::new(2027, 1, FirstDay::MONDAY);
        assert_eq!(mon.title, "JANUARY");
        assert_eq!(mon.weeks.len(), 5);
        assert_eq!(
            mon.weeks[0],
            [None, None, None, None, Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            mon.weeks[4],
            [
                Some(25),
                Some(26),
                Some(27),
                Some(28),
                Some(29),
                Some(30),
                Some(31)
            ]
        );
        let sun = Month::new(2027, 1, FirstDay::SUNDAY);
        assert_eq!(sun.weeks.len(), 6);
        assert_eq!(
            sun.weeks[0],
            [None, None, None, None, None, Some(1), Some(2)]
        );
        assert_eq!(sun.weeks[5], [Some(31), None, None, None, None, None, None]);
        assert_eq!(days(&sun), (1..=31).collect::<Vec<u8>>());

        // The last Monday-first week of December 2026 holds 28..31 and no January day.
        let dec = Month::new(2026, 12, FirstDay::MONDAY);
        assert_eq!(
            dec.weeks[4],
            [Some(28), Some(29), Some(30), Some(31), None, None, None]
        );
    }

    #[test]
    fn month_names_are_capitals() {
        let all: Vec<&str> = (1..=12).map(month_name).collect();
        assert_eq!(
            all,
            [
                "JANUARY",
                "FEBRUARY",
                "MARCH",
                "APRIL",
                "MAY",
                "JUNE",
                "JULY",
                "AUGUST",
                "SEPTEMBER",
                "OCTOBER",
                "NOVEMBER",
                "DECEMBER"
            ]
        );
        assert!(
            all.iter()
                .all(|n| n.chars().all(|c| c.is_ascii_uppercase()))
        );
        assert_eq!((month_name(0), month_name(13)), ("", ""));
        assert!(weeks(2026, 0, FirstDay::MONDAY).is_empty());
        assert!(weeks(2026, 13, FirstDay::SUNDAY).is_empty());
    }

    #[test]
    fn hand_angles_move_with_the_minutes() {
        let close =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        assert!(close(hand_angles(12, 0), (0.0, 0.0)));
        assert!(close(hand_angles(0, 0), (0.0, 0.0)));
        assert!(close(hand_angles(3, 0), (90.0, 0.0)));
        assert!(close(hand_angles(3, 30), (105.0, 180.0)));
        assert!(close(hand_angles(6, 45), (202.5, 270.0)));
        assert!(close(hand_angles(9, 15), (277.5, 90.0)));
        assert!(close(hand_angles(23, 59), (359.5, 354.0)));
        assert!(close(hand_angles(27, 75), hand_angles(3, 15)));
        for hour in 0..24u8 {
            for minute in 0..60u8 {
                let (h, m) = hand_angles(hour, minute);
                assert!((0.0..360.0).contains(&h) && (0.0..360.0).contains(&m));
            }
        }
    }

    #[test]
    fn windows_locale_reads() {
        assert_eq!(FirstDay::from_windows(0), FirstDay::MONDAY);
        assert_eq!(FirstDay::from_windows(6), FirstDay::SUNDAY);
        assert_eq!(FirstDay::from_windows(7), FirstDay::MONDAY);
        let first = first_day();
        assert!(first.0 < 7);
        assert_eq!(initials(first).len(), 7);
        let _ = hour24();
        let now = local_now();
        assert!(now.year >= 2000 && (1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 60);
    }
}
