//! The end date `--until`, `--valid-until` and `--for` ask for, shared by `confirm` and `remember`
//! (`commands/memory/shared.py::_End`, `_end_choice`, `_end_of_span`; `commands/parser_args.py::for_arg`).

use super::lifetimes::Lifetimes;
use super::{Outcome, bad_value, plus_days, refuse};
use crate::memories::MANUAL;
use crate::py::dates::iso_date;
use crate::yaml::Value;

/// `lifetimes.MAX_DAYS`: the longest span `--for` takes.
const MAX_DAYS: i64 = 36500;

/// `<N>d` with N from 1 to `MAX_DAYS`, written without a leading zero.
fn span_days(span: &str) -> Option<i64> {
    let digits = span.strip_suffix('d')?;
    let plain = digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0');
    plain
        .then(|| digits.parse::<i64>().ok())
        .flatten()
        .filter(|days| *days <= MAX_DAYS)
}

/// What `--for` takes, for a refusal.
pub(in crate::memories) const SPANS: &str = "Nd (1d to 36500d), none or default";

/// Whether the parser of Python takes `--for SPAN` (`for_arg`): `none`, `default` or `<N>d`.
#[must_use]
pub fn span_parses(span: &str) -> bool {
    matches!(span, "none" | "default") || span_days(span).is_some()
}

/// The end date a flag asked for (`_End`): whether one was chosen, the date (`None`: no date) and the mark.
pub(in crate::memories) struct End {
    pub(in crate::memories) chosen: bool,
    pub(in crate::memories) date: Option<String>,
    pub(in crate::memories) mark: Option<&'static str>,
}

impl End {
    pub(in crate::memories) fn not_chosen() -> Self {
        Self {
            chosen: false,
            date: None,
            mark: None,
        }
    }

    /// `_end_changes`: the keys `update` takes for this end.
    pub(in crate::memories) fn changes(&self) -> Vec<(String, Option<Value>)> {
        vec![
            ("valid_until".to_owned(), self.date.clone().map(Value::Date)),
            (
                "valid_until_set".to_owned(),
                self.mark.map(|mark| Value::Str(mark.to_owned())),
            ),
        ]
    }

    /// `_end_text`.
    pub(in crate::memories) fn text(&self) -> String {
        self.date.as_ref().map_or_else(
            || "no end date".to_owned(),
            |date| format!("valid until {date}"),
        )
    }
}

/// The end flags as typed; `--until` and `--valid-until` are two options for Python's `_end_choice`.
#[derive(Debug, Default, Clone, Copy)]
pub(in crate::memories) struct EndFlags<'a> {
    pub(in crate::memories) until: Option<&'a str>,
    pub(in crate::memories) valid_until: Option<&'a str>,
    /// `--for`.
    pub(in crate::memories) span: Option<&'a str>,
}

/// `_end_choice`: the end the flags ask for. `Err` is the refusal (two flags, a value that is no date).
pub(in crate::memories) fn end_choice(
    flags: EndFlags,
    kind: &str,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<End, Outcome> {
    let given = [
        ("--until", flags.until),
        ("--valid-until", flags.valid_until),
    ]
    .into_iter()
    .filter_map(|(flag, value)| value.map(|value| (flag, value)))
    .collect::<Vec<_>>();
    match (given.as_slice(), flags.span) {
        ([_, _], _) => Err(refuse(
            "--until and --valid-until are one flag: give only one",
        )),
        ([(flag, _)], Some(_)) => Err(refuse(&format!("{flag} and --for cannot be used together"))),
        ([(flag, until)], None) => match iso_date(until) {
            Ok(date) => Ok(End {
                chosen: true,
                date: Some(date),
                mark: Some(MANUAL),
            }),
            Err(_) => Err(bad_value(flag, until, "YYYY-MM-DD")),
        },
        (_, span) => end_of_span(span, kind, today, lifetimes),
    }
}

/// `_end_of_span`: `<N>d`, `none`, `default` or (`None`) no end chosen.
fn end_of_span(
    span: Option<&str>,
    kind: &str,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<End, Outcome> {
    match span {
        None => Ok(End::not_chosen()),
        Some("default") => Ok(End {
            chosen: true,
            date: lifetimes.end(kind, today)?,
            mark: None,
        }),
        Some("none") => Ok(End {
            chosen: true,
            date: None,
            mark: Some(MANUAL),
        }),
        Some(span) => {
            let Some(days) = span_days(span) else {
                return Err(refuse(&format!("{span} is not a value of --for.")));
            };
            match plus_days(today, days) {
                Some(date) => Ok(End {
                    chosen: true,
                    date: Some(date),
                    mark: Some(MANUAL),
                }),
                None => Err(refuse("the end date would be past the year 9999")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::span_days;

    #[test]
    fn a_span_is_whole_days_from_1_to_the_limit_without_a_leading_zero() {
        assert_eq!(span_days("3d"), Some(3));
        assert_eq!(span_days("36500d"), Some(36500));
        for bad in [
            "0d", "03d", "36501d", "d", "3", "3D", "-3d", "3.0d", "\u{663}d",
        ] {
            assert_eq!(span_days(bad), None, "{bad:?}");
        }
    }
}
