//! `datetime.date.fromisoformat` (calendar, week and basic forms) and day arithmetic on its result.

use super::repr::repr_str;

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Days since 1970-01-01 of an ISO date `YYYY-MM-DD` that `iso_date` produced.
#[must_use]
pub fn epoch_days(date: &str) -> Option<i64> {
    let part = |range: std::ops::Range<usize>| date.get(range).and_then(digits);
    Some(days_from_civil(part(0..4)?, part(5..7)?, part(8..10)?))
}

/// Monday = 0, as `date.weekday()`.
fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (days_from_civil(year, month, day) + 3).rem_euclid(7)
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
    let last = match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=last).contains(&day) {
        return Err("day is out of range for month".into());
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

fn week_date(year: i64, week: i64, day: i64) -> Option<Result<String, String>> {
    let first = weekday(year, 1, 1);
    if year < 1 || !(1..=7).contains(&day) || !(1..=53).contains(&week) {
        return None;
    }
    if week == 53 && first != 3 && !(first == 2 && leap(year)) {
        return None;
    }
    let monday = days_from_civil(year, 1, 4) - weekday(year, 1, 4);
    let (y, m, d) = civil_from_days(monday + (week - 1) * 7 + day - 1);
    Some(calendar_date(y, m, d))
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
    use super::iso_date;

    #[test]
    fn iso_dates_and_weeks() {
        assert_eq!(iso_date("20261205").as_deref(), Ok("2026-12-05"));
        assert_eq!(iso_date("2026-W50-5").as_deref(), Ok("2026-12-11"));
        assert_eq!(iso_date("2026W50").as_deref(), Ok("2026-12-07"));
        assert!(iso_date("2025-W53-1").is_err());
        assert_eq!(
            iso_date("2026-02-30"),
            Err("day is out of range for month".into())
        );
    }
}
