//! Calendar math for the calendar view.
//!
//! Dates are ISO-8601 `YYYY-MM-DD` strings on the wire because that is what the
//! resources already store. This module parses them for real (leap years, month
//! lengths, day-of-week) instead of bucketing rows by `id % 7` or assuming every
//! month has 30 days.
//!
//! The conversions use Howard Hinnant's `days_from_civil`/`civil_from_days`
//! algorithms, which are exact for the proleptic Gregorian calendar, so the same
//! code produces the same month grid on every platform and needs no timezone
//! database.

use serde::{Deserialize, Serialize};

/// A parsed calendar date (proleptic Gregorian, no time or zone).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CivilDate {
    pub year: i32,
    /// 1-12.
    pub month: u32,
    /// 1-31.
    pub day: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateError {
    /// Not `YYYY-MM-DD` (or `YYYY/MM/DD`, which is also accepted).
    Format,
    MonthOutOfRange(u32),
    DayOutOfRange {
        day: u32,
        month: u32,
    },
    YearOutOfRange(i32),
}

impl std::fmt::Display for DateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format => write!(f, "expected a date formatted as YYYY-MM-DD"),
            Self::MonthOutOfRange(month) => write!(f, "month {month} is outside 1-12"),
            Self::DayOutOfRange { day, month } => {
                write!(f, "day {day} does not exist in month {month}")
            }
            Self::YearOutOfRange(year) => write!(f, "year {year} is outside 1-9999"),
        }
    }
}

impl std::error::Error for DateError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    /// Monday-based index, 0-6.
    pub fn index(self) -> u32 {
        match self {
            Self::Monday => 0,
            Self::Tuesday => 1,
            Self::Wednesday => 2,
            Self::Thursday => 3,
            Self::Friday => 4,
            Self::Saturday => 5,
            Self::Sunday => 6,
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Monday => "Mon",
            Self::Tuesday => "Tue",
            Self::Wednesday => "Wed",
            Self::Thursday => "Thu",
            Self::Friday => "Fri",
            Self::Saturday => "Sat",
            Self::Sunday => "Sun",
        }
    }

    pub fn is_weekend(self) -> bool {
        matches!(self, Self::Saturday | Self::Sunday)
    }

    pub fn from_index(index: u32) -> Self {
        match index % 7 {
            0 => Self::Monday,
            1 => Self::Tuesday,
            2 => Self::Wednesday,
            3 => Self::Thursday,
            4 => Self::Friday,
            5 => Self::Saturday,
            _ => Self::Sunday,
        }
    }
}

pub const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

impl CivilDate {
    pub fn new(year: i32, month: u32, day: u32) -> Result<Self, DateError> {
        if !(1..=9999).contains(&year) {
            return Err(DateError::YearOutOfRange(year));
        }
        if !(1..=12).contains(&month) {
            return Err(DateError::MonthOutOfRange(month));
        }
        if day < 1 || day > days_in_month(year, month) {
            return Err(DateError::DayOutOfRange { day, month });
        }
        Ok(Self { year, month, day })
    }

    /// Parses `YYYY-MM-DD` (a leading `+`/`-` year is rejected on purpose: the
    /// resources only ever hold ordinary dates). A trailing time component is
    /// ignored, so `2026-03-04T10:00:00Z` parses to `2026-03-04`.
    pub fn parse(raw: &str) -> Result<Self, DateError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(DateError::Format);
        }
        // Cut off a time part if one is present.
        let date_part = trimmed
            .split(['T', ' '])
            .next()
            .unwrap_or(trimmed)
            .replace('/', "-");
        let mut parts = date_part.split('-');
        let year_raw = parts.next().ok_or(DateError::Format)?;
        let month_raw = parts.next().ok_or(DateError::Format)?;
        let day_raw = parts.next().ok_or(DateError::Format)?;
        if parts.next().is_some() {
            return Err(DateError::Format);
        }
        if year_raw.len() != 4
            || !year_raw.chars().all(|c| c.is_ascii_digit())
            || !month_raw.chars().all(|c| c.is_ascii_digit())
            || !day_raw.chars().all(|c| c.is_ascii_digit())
            || month_raw.is_empty()
            || day_raw.is_empty()
            || month_raw.len() > 2
            || day_raw.len() > 2
        {
            return Err(DateError::Format);
        }
        let year: i32 = year_raw.parse().map_err(|_| DateError::Format)?;
        let month: u32 = month_raw.parse().map_err(|_| DateError::Format)?;
        let day: u32 = day_raw.parse().map_err(|_| DateError::Format)?;
        Self::new(year, month, day)
    }

    /// Parses a date out of a free-form field, returning `None` for anything
    /// that is not a date (so an empty `created_at` never shows up in a cell).
    pub fn try_parse(raw: &str) -> Option<Self> {
        Self::parse(raw).ok()
    }

    pub fn to_iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Days since 1970-01-01 (negative before it).
    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    pub fn from_days_since_epoch(days: i64) -> Result<Self, DateError> {
        let (year, month, day) = civil_from_days(days);
        Self::new(year, month, day)
    }

    pub fn weekday(self) -> Weekday {
        // 1970-01-01 was a Thursday.
        let index = (self.days_since_epoch() + 3).rem_euclid(7) as u32;
        Weekday::from_index(index)
    }

    pub fn add_days(self, days: i64) -> Result<Self, DateError> {
        Self::from_days_since_epoch(self.days_since_epoch() + days)
    }

    pub fn is_weekend(self) -> bool {
        self.weekday().is_weekend()
    }

    pub fn first_of_month(self) -> Self {
        Self {
            year: self.year,
            month: self.month,
            day: 1,
        }
    }

    pub fn month_name(self) -> &'static str {
        MONTH_NAMES[(self.month - 1) as usize]
    }

    pub fn days_in_month(self) -> u32 {
        days_in_month(self.year, self.month)
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400; // [0, 399]
    let month = month as i32;
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day as i32 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    (era * 146_097 + day_of_era - 719_468) as i64
}

/// Howard Hinnant's `civil_from_days`.
pub(crate) fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = (days - era * 146_097) as i32; // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era as i32 * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

/// One cell of a month grid. `in_focus_month` is false for the leading/trailing
/// days borrowed from the neighbouring months.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonthCell {
    pub date: CivilDate,
    pub in_focus_month: bool,
}

/// A month rendered as whole Monday-based weeks.
///
/// The grid always starts on a Monday and ends on a Sunday, so the number of
/// weeks is 4-6 depending on where the month falls, and the UI can render a
/// fixed-width table per week.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthGrid {
    pub year: i32,
    pub month: u32,
    pub label: String,
    pub weeks: Vec<Vec<MonthCell>>,
}

impl MonthGrid {
    pub fn weeks_count(&self) -> usize {
        self.weeks.len()
    }

    pub fn cells(&self) -> impl Iterator<Item = MonthCell> + '_ {
        self.weeks.iter().flat_map(|week| week.iter().copied())
    }

    /// `true` when `date` falls inside the focus month (used to dim the
    /// out-of-month cells without re-deriving the date).
    pub fn contains(&self, date: CivilDate) -> bool {
        date.year == self.year && date.month == self.month
    }
}

/// Builds the Monday-based month grid that contains `anchor`.
pub fn month_grid(anchor: CivilDate) -> MonthGrid {
    let first = anchor.first_of_month();
    let leading = first.weekday().index() as i64;
    let start = first.add_days(-leading).unwrap_or(first);

    let mut weeks = Vec::new();
    let mut cursor = start;
    loop {
        let mut week = Vec::with_capacity(7);
        for offset in 0..7 {
            let date = cursor.add_days(offset).unwrap_or(cursor);
            week.push(MonthCell {
                date,
                in_focus_month: date.month == anchor.month && date.year == anchor.year,
            });
        }
        let last = week[6].date;
        weeks.push(week);

        // Stop once the week covers the end of the focus month.
        let month_end = CivilDate {
            year: anchor.year,
            month: anchor.month,
            day: days_in_month(anchor.year, anchor.month),
        };
        if last >= month_end || weeks.len() == 6 {
            break;
        }
        cursor = match last.add_days(1) {
            Ok(next) => next,
            Err(_) => break,
        };
    }

    MonthGrid {
        year: anchor.year,
        month: anchor.month,
        label: format!("{} {}", anchor.month_name(), anchor.year),
        weeks,
    }
}

/// Groups `(date_string, item)` pairs into the month grid, so a calendar view
/// can render real records per day. Unparseable dates are returned separately
/// instead of being dropped.
pub fn bucket_by_day<T>(
    anchor: CivilDate,
    items: impl IntoIterator<Item = (String, T)>,
) -> (
    MonthGrid,
    std::collections::BTreeMap<CivilDate, Vec<T>>,
    Vec<T>,
) {
    let grid = month_grid(anchor);
    let mut buckets: std::collections::BTreeMap<CivilDate, Vec<T>> =
        std::collections::BTreeMap::new();
    let mut undated = Vec::new();

    for (raw, item) in items {
        match CivilDate::parse(&raw) {
            Ok(date) => buckets.entry(date).or_default().push(item),
            Err(_) => undated.push(item),
        }
    }

    (grid, buckets, undated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_and_rejects_junk() {
        assert_eq!(
            CivilDate::parse("2026-03-04").unwrap(),
            CivilDate {
                year: 2026,
                month: 3,
                day: 4
            }
        );
        assert_eq!(
            CivilDate::parse(" 2026/3/4 ").unwrap(),
            CivilDate {
                year: 2026,
                month: 3,
                day: 4
            }
        );
        assert_eq!(CivilDate::parse("2026-03-04T10:11:12Z").unwrap().day, 4);
        assert_eq!(
            CivilDate::parse("2026-02-30"),
            Err(DateError::DayOutOfRange { day: 30, month: 2 })
        );
        assert_eq!(
            CivilDate::parse("2026-13-01"),
            Err(DateError::MonthOutOfRange(13))
        );
        assert_eq!(CivilDate::parse("26-01-01"), Err(DateError::Format));
        assert_eq!(CivilDate::parse(""), Err(DateError::Format));
        assert_eq!(CivilDate::parse("not a date"), Err(DateError::Format));
        assert_eq!(CivilDate::try_parse(""), None);
    }

    #[test]
    fn leap_years_are_real() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert!(!is_leap_year(2026));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn epoch_conversions_round_trip() {
        assert_eq!(CivilDate::new(1970, 1, 1).unwrap().days_since_epoch(), 0);
        assert_eq!(
            CivilDate::new(2026, 12, 14).unwrap().days_since_epoch(),
            20_801
        );
        for days in [-1000, -1, 0, 1, 12_345, 20_801, 100_000] {
            let date = CivilDate::from_days_since_epoch(days).unwrap();
            assert_eq!(date.days_since_epoch(), days, "{date:?}");
        }
    }

    #[test]
    fn weekdays_match_the_real_calendar() {
        assert_eq!(
            CivilDate::parse("1970-01-01").unwrap().weekday(),
            Weekday::Thursday
        );
        assert_eq!(
            CivilDate::parse("2026-12-14").unwrap().weekday(),
            Weekday::Monday
        );
        assert_eq!(
            CivilDate::parse("2026-12-19").unwrap().weekday(),
            Weekday::Saturday
        );
        assert!(CivilDate::parse("2026-12-20").unwrap().is_weekend());
        assert!(!CivilDate::parse("2026-12-18").unwrap().is_weekend());
    }

    #[test]
    fn month_grid_is_monday_based_and_whole_weeks() {
        let grid = month_grid(CivilDate::parse("2026-02-15").unwrap());
        assert_eq!(grid.label, "February 2026");
        for week in &grid.weeks {
            assert_eq!(week.len(), 7);
            assert_eq!(week[0].date.weekday(), Weekday::Monday);
            assert_eq!(week[6].date.weekday(), Weekday::Sunday);
        }
        // February 2026 starts on a Sunday and has 28 days -> 5 weeks.
        assert_eq!(grid.weeks_count(), 5);
        let in_month: Vec<_> = grid.cells().filter(|cell| cell.in_focus_month).collect();
        assert_eq!(in_month.len(), 28);
        assert_eq!(in_month.first().unwrap().date.day, 1);
        assert_eq!(in_month.last().unwrap().date.day, 28);
    }

    #[test]
    fn month_grid_handles_the_worst_case_layout() {
        // March 2026 starts on a Sunday and has 31 days: 6 weeks.
        let grid = month_grid(CivilDate::parse("2026-03-10").unwrap());
        assert_eq!(grid.weeks_count(), 6);
        assert_eq!(grid.cells().filter(|cell| cell.in_focus_month).count(), 31);
        // A month that starts on a Monday and has 28 days is exactly 4 weeks.
        let grid = month_grid(CivilDate::parse("2027-02-10").unwrap());
        assert_eq!(grid.weeks_count(), 4);
    }

    #[test]
    fn buckets_records_by_their_real_date() {
        let anchor = CivilDate::parse("2026-03-01").unwrap();
        let items = vec![
            ("2026-03-02".to_string(), "a"),
            ("2026-03-02T09:30:00Z".to_string(), "b"),
            ("2026-03-15".to_string(), "c"),
            ("".to_string(), "undated"),
            ("someday".to_string(), "also undated"),
        ];
        let (grid, buckets, undated) = bucket_by_day(anchor, items);
        assert_eq!(grid.month, 3);
        assert_eq!(buckets[&CivilDate::parse("2026-03-02").unwrap()].len(), 2);
        assert_eq!(buckets[&CivilDate::parse("2026-03-15").unwrap()].len(), 1);
        assert_eq!(undated.len(), 2);
    }

    #[test]
    fn iso_formatting_is_zero_padded() {
        assert_eq!(CivilDate::new(2026, 3, 4).unwrap().to_iso(), "2026-03-04");
        assert_eq!(CivilDate::new(999, 12, 31).unwrap().to_iso(), "0999-12-31");
    }

    #[test]
    fn add_days_crosses_month_and_year_boundaries() {
        let date = CivilDate::parse("2026-12-31").unwrap();
        assert_eq!(date.add_days(1).unwrap().to_iso(), "2027-01-01");
        assert_eq!(date.add_days(-365).unwrap().to_iso(), "2025-12-31");
    }
}
