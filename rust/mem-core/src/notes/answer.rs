//! The answers of the note commands that more than one of them gives or reads.

use crate::memories::{Outcome, done};

pub(super) fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// What an outcome that ended the call says, for a message that adds to it.
pub(in crate::notes) fn reason(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Defer(deferral) => deferral.why.to_string(),
        Outcome::Done { stderr, .. } => stderr.trim_end().trim_start_matches("mem: ").to_owned(),
    }
}
