//! The options of `mem confirm` / `mem observe` as typed (`commands/memory/marks.py`: the parser) and the end date
//! they ask for (`command::end`).

use crate::memories::command::end::{EndFlags, span_parses};
use crate::memories::command::refuse;
use crate::memories::command::{Outcome, strict_date};

const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];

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

impl Options<'_> {
    /// The values the parser of Python refuses (`for_arg`, the `--outcome` choices, `date_arg`): the call is handed
    /// back, and the binary answers the refusal from its option table.
    pub(super) fn parsed(&self) -> Result<(), Outcome> {
        let span_ok = self.span.is_none_or(span_parses);
        let outcome_ok = self.outcome.is_none_or(|o| OUTCOMES.contains(&o));
        let seen_ok = self.seen_on.is_none_or(|day| strict_date(day).is_some());
        if span_ok && outcome_ok && seen_ok {
            Ok(())
        } else {
            Err(refuse(
                "a value of --for, --outcome or --seen-on is not valid.",
            ))
        }
    }
}

impl<'a> Options<'a> {
    /// The end flags of the call (`--valid-until` is `remember`'s alone).
    pub(super) fn end_flags(&self) -> EndFlags<'a> {
        EndFlags {
            until: self.until,
            valid_until: None,
            span: self.span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Options;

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
