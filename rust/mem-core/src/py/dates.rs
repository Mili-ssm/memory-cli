//! `datetime.date.fromisoformat` (calendar, week and basic forms) and day arithmetic on its result.

use jiff::civil::{Date, ISOWeekDate, Weekday};

use super::repr::repr_str;

fn civil(year: i64, month: i64, day: i64) -> Option<Date> {
    Date::new(
        i16::try_from(year).ok()?,
        i8::try_from(month).ok()?,
        i8::try_from(day).ok()?,
    )
    .ok()
}

/// Days since 1970-01-01 of a proleptic Gregorian date; `None` for a date that does not exist.
#[must_use]
pub fn epoch_day(year: i64, month: i64, day: i64) -> Option<i64> {
    let span = civil(year, month, day)?
        .since(Date::constant(1970, 1, 1))
        .ok()?;
    Some(i64::from(span.get_days()))
}

/// Days since 1970-01-01 of an ISO date `YYYY-MM-DD` that `iso_date` produced.
#[must_use]
pub fn epoch_days(date: &str) -> Option<i64> {
    let part = |range: std::ops::Range<usize>| date.get(range).and_then(digits);
    epoch_day(part(0..4)?, part(5..7)?, part(8..10)?)
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn invalid(text: &str) -> String {
    let mut quoted = String::new();
    repr_str(&mut quoted, text);
    format!("Invalid isoformat string: {quoted}")
}

fn calendar_date(year: i64, month: i64, day: i64) -> Result<String, String> {
    if !(1..=9999).contains(&year) {
        return Err(format!("year {year} is out of range"));
    }
    if !(1..=12).contains(&month) {
        return Err("month must be in 1..12".into());
    }
    if civil(year, month, day).is_none() {
        return Err("day is out of range for month".into());
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

fn week_date(year: i64, week: i64, day: i64) -> Option<Result<String, String>> {
    if year < 1 || !(1..=7).contains(&day) || !(1..=53).contains(&week) {
        return None;
    }
    let weekday = Weekday::from_monday_one_offset(i8::try_from(day).ok()?).ok()?;
    let found = ISOWeekDate::new(i16::try_from(year).ok()?, i8::try_from(week).ok()?, weekday);
    let Ok(found) = found else {
        // Year 9999 ends on Friday of week 52: its Saturday and Sunday are already in year 10000.
        return (year == 9999 && week == 52).then(|| calendar_date(10_000, 1, day - 5));
    };
    let date = found.date();
    Some(calendar_date(
        i64::from(date.year()),
        i64::from(date.month()),
        i64::from(date.day()),
    ))
}

/// `datetime.date.fromisoformat(text)` as Python 3.12 reads it: the ISO text `YYYY-MM-DD`, or the error message.
///
/// # Errors
/// The `ValueError` message Python raises.
pub fn iso_date(text: &str) -> Result<String, String> {
    let ascii = text.is_ascii();
    let part =
        |range: std::ops::Range<usize>| ascii.then(|| text.get(range)).flatten().and_then(digits);
    let at = |index: usize| ascii.then(|| text.as_bytes().get(index).copied()).flatten();
    let parsed = match text.len() {
        10 if at(4) == Some(b'-') && at(7) == Some(b'-') => part(0..4)
            .zip(part(5..7))
            .zip(part(8..10))
            .map(|((y, m), d)| (y, m, d, false)),
        10 if at(4) == Some(b'-') && at(5) == Some(b'W') && at(8) == Some(b'-') => part(0..4)
            .zip(part(6..8))
            .zip(part(9..10))
            .map(|((y, w), d)| (y, w, d, true)),
        8 if at(4) == Some(b'-') && at(5) == Some(b'W') => {
            part(0..4).zip(part(6..8)).map(|(y, w)| (y, w, 1, true))
        }
        8 if at(4) == Some(b'W') => part(0..4)
            .zip(part(5..7))
            .zip(part(7..8))
            .map(|((y, w), d)| (y, w, d, true)),
        8 => part(0..4)
            .zip(part(4..6))
            .zip(part(6..8))
            .map(|((y, m), d)| (y, m, d, false)),
        7 if at(4) == Some(b'W') => part(0..4).zip(part(5..7)).map(|(y, w)| (y, w, 1, true)),
        _ => None,
    };
    match parsed {
        Some((y, m, d, false)) => calendar_date(y, m, d),
        Some((y, w, d, true)) => week_date(y, w, d).unwrap_or_else(|| Err(invalid(text))),
        None => Err(invalid(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::{epoch_day, iso_date};

    #[test]
    fn epoch_days_of_known_dates() {
        assert_eq!(epoch_day(1970, 1, 1), Some(0));
        assert_eq!(epoch_day(2000, 3, 1), Some(11_017));
        assert_eq!(epoch_day(1, 1, 1), Some(-719_162));
        assert_eq!(epoch_day(1900, 2, 29), None);
    }

    #[test]
    fn iso_dates_and_weeks() {
        assert_eq!(iso_date("20261205").as_deref(), Ok("2026-12-05"));
        assert_eq!(iso_date("2026-W50-5").as_deref(), Ok("2026-12-11"));
        assert_eq!(iso_date("2026W50").as_deref(), Ok("2026-12-07"));
        assert!(iso_date("2025-W53-1").is_err());
        assert_eq!(iso_date("2020-W53-7").as_deref(), Ok("2021-01-03"));
        assert_eq!(iso_date("0001-W01-1").as_deref(), Ok("0001-01-01"));
        assert_eq!(iso_date("9999-W52-5").as_deref(), Ok("9999-12-31"));
        assert_eq!(
            iso_date("9999-W52-6"),
            Err("year 10000 is out of range".into())
        );
        assert_eq!(iso_date("2024-02-29").as_deref(), Ok("2024-02-29"));
        assert_eq!(
            iso_date("2023-02-29"),
            Err("day is out of range for month".into())
        );
        assert_eq!(
            iso_date("2026-02-30"),
            Err("day is out of range for month".into())
        );
    }
}
