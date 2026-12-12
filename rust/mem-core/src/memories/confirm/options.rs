//! The options of `mem confirm` / `mem observe` as typed (`commands/memory/marks.py`: the parser) and the end date
//! they ask for (`commands/memory/shared.py::_end_choice`, `_end_of_span`).

use crate::memories::MANUAL;
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{
    Outcome, defer_byte_exact, defer_unported, plus_days, refuse, strict_date,
};
use crate::py::dates::iso_date;
use crate::yaml::Value;

const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];
/// `lifetimes.MAX_DAYS`: the longest span `--for` takes.
const MAX_DAYS: i64 = 36500;

/// What the command line gave besides the handle and `--global`, each value as typed.
#[derive(Debug, Default, Clone, Copy)]
pub struct Options<'a> {
    pub until: Option<&'a str>,
    /// `--for`.
    pub span: Option<&'a str>,
    pub source: Option<&'a str>,
    pub note: Option<&'a str>,
    pub outcome: Option<&'a str>,
    pub seen_on: Option<&'a str>,
    pub by_owner: bool,
}

/// `<N>d` with N from 1 to `MAX_DAYS`, written without a leading zero.
fn span_days(span: &str) -> Option<i64> {
    let digits = span.strip_suffix('d')?;
    let plain = digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0');
    plain
        .then(|| digits.parse::<i64>().ok())
        .flatten()
        .filter(|days| *days <= MAX_DAYS)
}

impl Options<'_> {
    /// The values the parser of Python refuses (`for_arg`, the `--outcome` choices, `date_arg`): the call goes to
    /// Python, which words the error.
    pub(super) fn parsed(&self) -> Result<(), Outcome> {
        let span_ok = self
            .span
            .is_none_or(|span| matches!(span, "none" | "default") || span_days(span).is_some());
        let outcome_ok = self.outcome.is_none_or(|o| OUTCOMES.contains(&o));
        let seen_ok = self.seen_on.is_none_or(|day| strict_date(day).is_some());
        if span_ok && outcome_ok && seen_ok {
            Ok(())
        } else {
            defer_byte_exact("a value the parser refuses")
        }
    }
}

/// The end date a flag asked for (`_End`): whether one was chosen, the date (`None`: no date) and the mark.
pub(super) struct End {
    pub(super) chosen: bool,
    pub(super) date: Option<String>,
    pub(super) mark: Option<&'static str>,
}

impl End {
    pub(super) fn not_chosen() -> Self {
        Self {
            chosen: false,
            date: None,
            mark: None,
        }
    }

    /// `_end_changes`: the keys `update` takes for this end.
    pub(super) fn changes(&self) -> Vec<(String, Option<Value>)> {
        vec![
            ("valid_until".to_owned(), self.date.clone().map(Value::Date)),
            (
                "valid_until_set".to_owned(),
                self.mark.map(|mark| Value::Str(mark.to_owned())),
            ),
        ]
    }

    /// `_end_text`.
    pub(super) fn text(&self) -> String {
        self.date.as_ref().map_or_else(
            || "no end date".to_owned(),
            |date| format!("valid until {date}"),
        )
    }
}

/// `_end_choice`: the end `--until` or `--for` ask for. `Err` is the refusal of Python (both flags) or the
/// deferral for a date Python words with its own repr.
pub(super) fn end_choice(
    options: &Options,
    kind: &str,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<End, Outcome> {
    match (options.until, options.span) {
        (Some(_), Some(_)) => Err(refuse("--until and --for cannot be used together")),
        (Some(until), None) => match iso_date(until) {
            Ok(date) => Ok(End {
                chosen: true,
                date: Some(date),
                mark: Some(MANUAL),
            }),
            Err(_) => defer_unported("a date Python reads in its own way"),
        },
        (None, None) => Ok(End::not_chosen()),
        (None, Some("default")) => Ok(End {
            chosen: true,
            date: lifetimes.end(kind, today)?,
            mark: None,
        }),
        (None, Some("none")) => Ok(End {
            chosen: true,
            date: None,
            mark: Some(MANUAL),
        }),
        (None, Some(span)) => {
            let Some(days) = span_days(span) else {
                return defer_byte_exact("a value the parser refuses");
            };
            match plus_days(today, days) {
                Some(date) => Ok(End {
                    chosen: true,
                    date: Some(date),
                    mark: Some(MANUAL),
                }),
                None => defer_unported("an end date past the year 9999"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, span_days};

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

    #[test]
    fn the_values_the_parser_of_python_refuses_are_deferred() {
        let ok = Options {
            span: Some("none"),
            outcome: Some("seen"),
            seen_on: Some("2026-12-01"),
            ..Options::default()
        };
        assert!(ok.parsed().is_ok());
        for bad in [
            Options {
                span: Some("week"),
                ..ok
            },
            Options {
                outcome: Some("lost"),
                ..ok
            },
            Options {
                seen_on: Some("2026-02-30"),
                ..ok
            },
        ] {
            assert!(bad.parsed().is_err());
        }
    }
}
