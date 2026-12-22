//! One model session of the pass on the run's runner (`run_session`, `run_on`, `read_object` and what goes with
//! them). No session starts once an interrupt is pending.

#![expect(
    clippy::implicit_hasher,
    reason = "a `HashMap` with the default hasher is what callers hold"
)]

use crate::driver::{Step, codex, session};
use mem_core::corroborate::{CODEX_IO_ADDENDUM, Spend};
use mem_core::headless::{self, Session};
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use mem_core::py::json::value::{PyValue, parse_value, parse_value_state};
use mem_core::runner::{self, NO_CODEX, Runner};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

pub const PROPOSE_MODEL: &str = "haiku";
pub const VERIFY_MODEL: &str = "haiku";
/// The second session of the automatic fill.
pub const CHECK_MODEL: &str = "haiku";
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(600);
/// The largest answer file that is read.
const MAX_FILE_BYTES: u64 = 1_000_000;

/// A run that cannot go on: `short` is the fixed reason the log line keeps, `detail` goes to the run's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopError {
    pub short: &'static str,
    pub detail: String,
}

/// How one session ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub has_result: bool,
    pub error: bool,
    /// USD of a Claude session with a result, else 0 (Codex reports none).
    pub cost: f64,
    /// Tokens of a Codex session, else 0.
    pub tokens: i64,
    /// `because`: `: <why>` of a session that failed with a reason, else empty.
    pub because: String,
}

/// An interrupt as the error that ends a run.
pub(super) fn interrupted() -> Step<()> {
    interrupt::check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))
}

/// One session of `spec` in `work` on the runner of `spend`, which takes what it spent; `process` is this process's
/// environment. Codex writes its output file `out` in `work`, its whole sandbox: without it the session failed.
///
/// # Errors
/// `KeyboardInterrupt`; what Python raises for a binary that is missing or cannot run, or an output it cannot read.
pub fn run_on(
    spend: &mut Spend,
    process: &HashMap<String, String>,
    work: &Path,
    spec: &Session,
    out: Option<&Path>,
) -> Result<Answer, PyError> {
    interrupted()?;
    let done = if spend.runner == Runner::Codex {
        codex_answer(spend, process, work, spec, out)
    } else {
        claude_answer(spend, process, work, spec)
    };
    interrupted()?;
    done
}

fn claude_answer(
    spend: &mut Spend,
    process: &HashMap<String, String>,
    work: &Path,
    spec: &Session,
) -> Step<Answer> {
    let env = runner::session_env(process);
    let done = session::ask(&headless::command(spec), work, &env, SESSION_TIMEOUT)?;
    let cost = if done.has_result { done.cost } else { 0.0 };
    spend.claude(cost);
    Ok(Answer {
        has_result: done.has_result,
        error: done.error,
        cost,
        tokens: 0,
        because: String::new(),
    })
}

fn codex_answer(
    spend: &mut Spend,
    process: &HashMap<String, String>,
    work: &Path,
    spec: &Session,
    out: Option<&Path>,
) -> Step<Answer> {
    let spec = Session {
        prompt: format!("{}\n\n{CODEX_IO_ADDENDUM}", spec.prompt),
        ..spec.clone()
    };
    let done = codex::ask(process, &spec, work, SESSION_TIMEOUT)?;
    spend.codex(done.tokens);
    let cap = runner::token_cap(process);
    let failure = if i128::from(spend.tokens) > cap {
        Some(format!(
            ": {} tokens exceeded the token cap {cap}",
            spend.tokens
        ))
    } else {
        out.filter(|out| done.has_result && !out.is_file())
            .map(|out| {
                let name = out.file_name().unwrap_or_default().to_string_lossy();
                format!(": it wrote no {name}")
            })
    };
    let has_result = done.has_result && failure.is_none();
    Ok(Answer {
        has_result,
        error: !has_result,
        cost: 0.0,
        tokens: done.tokens,
        because: failure.unwrap_or(done.reason),
    })
}

/// Why a Codex run cannot start a session, or `None` (also for a Claude run).
#[must_use]
pub fn missing_codex(spend: &Spend, process: &HashMap<String, String>) -> Option<&'static str> {
    (spend.runner == Runner::Codex && runner::find_codex(process).is_none()).then_some(NO_CODEX)
}

/// [`read_object`] that also holds a text with a lone surrogate, so that one item can be refused and not the file.
pub(super) fn read_value(path: &Path) -> Option<PyValue> {
    parse_value_state(&answer_text(path)?).ok().flatten()
}

/// The text of `path`, or `None` when it is missing, too large or not UTF-8.
fn answer_text(path: &Path) -> Option<String> {
    let found = fs::metadata(path).ok()?;
    if !found.is_file() || found.len() > MAX_FILE_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// The JSON of `path`, or `None` when it is missing, too large or not JSON.
#[must_use]
pub fn read_object(path: &Path) -> Option<PyValue> {
    parse_value(&answer_text(path)?).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_BYTES, read_object};

    #[test]
    fn an_answer_file_that_is_missing_too_large_or_no_json_reads_as_none() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let path = dir.path().join("groups.json");
        assert_eq!(read_object(&path), None);
        assert_eq!(read_object(dir.path()), None);
        for (text, held) in [
            ("{\"groups\": []}".to_owned(), true),
            ("{half".to_owned(), false),
            (
                format!(
                    "[{}1]",
                    " ".repeat(usize::try_from(MAX_FILE_BYTES).expect("small"))
                ),
                false,
            ),
        ] {
            std::fs::write(&path, &text).expect("write");
            assert_eq!(read_object(&path).is_some(), held, "{} bytes", text.len());
        }
    }
}
