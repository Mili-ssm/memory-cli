//! The runner of a background pass: `claude` or `codex` (ADR 0037; `core/runner.py`, `core/codex_pass.py`). Which
//! runner a setting names, the Codex binary, its argv and environment, one Codex session and its output.
//!
//! - `session` (here): the binary, the argv, the environment, the process.
//! - [`auth`]: the login Codex may refresh, synced back and dropped after the run.
//! - `outcome`: `codex exec --json` events as one result.
//!
//! Every function takes the process environment as `env` (Python reads `os.environ`), so no decision hides one.

pub mod auth;
mod outcome;
mod session;

pub use outcome::{Outcome, parse_codex};
pub use session::{
    CodexRaw, codex_command, codex_env, codex_model, find_codex, make_private, over_cap, run_codex,
    session_env, token_cap,
};

use crate::py::{PyError, repr};
use std::collections::HashMap;

/// The process environment as text.
pub type Env = HashMap<String, String>;

/// `codex_pass.NO_CODEX`.
pub const NO_CODEX: &str = "no codex binary (MEM_CODEX, PATH or the VS Code extension)";

/// What a setting can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    Claude,
    Codex,
}

impl Runner {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

/// `resolve_runner` over the sources in their order (name, value): the first whose value is not blank wins, an
/// unknown one is a `ValueError` naming its source; none is `claude`.
///
/// # Errors
/// `ValueError` for a value that is no runner.
pub fn resolve(sources: &[(&str, &str)]) -> Result<Runner, PyError> {
    for (source, value) in sources {
        let value = crate::py::strip(value);
        if value.is_empty() {
            continue;
        }
        return match value {
            "claude" => Ok(Runner::Claude),
            "codex" => Ok(Runner::Codex),
            _ => Err(PyError::value(format!(
                "{source}: runner {} is not one of claude, codex",
                repr(value)
            ))),
        };
    }
    Ok(Runner::Claude)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_set_source_decides_and_a_bad_one_names_itself() {
        let blank = ("MEM_RUNNER", "  ");
        assert_eq!(resolve(&[blank, ("x", " codex ")]), Ok(Runner::Codex));
        assert_eq!(resolve(&[blank]), Ok(Runner::Claude));
        let error = resolve(&[blank, ("the runner config file", " b'x ")]).unwrap_err();
        assert_eq!(
            error.message,
            "the runner config file: runner \"b'x\" is not one of claude, codex"
        );
        assert_eq!(
            resolve(&[("a", "claude"), ("b", "bogus")]),
            Ok(Runner::Claude)
        );
    }
}
