//! The spec and the runner of one `claude -p` session, shared by every driver that starts one
//! (`core/headless.py`, `core/mem_child.py` `session_env`).
//!
//! - `command`: the `Session` spec, its argv, the prompt-on-stdin rule for `.cmd`/`.bat` launchers, the env.
//! - `decode`: session bytes as text, with `errors` as a parameter.
//! - `parse`: the facts of a stream-json session.
//! - `run_raw` (here): the runner; the process half is `platform::capture`.
//!
//! Not ported: `headless.session_env` (corroborate's env); no driver here needs it yet.

#![expect(
    clippy::implicit_hasher,
    reason = "a `HashMap` with the default hasher is what callers hold; a generic hasher would only add noise"
)]

mod command;
mod decode;
mod parse;

pub use command::{
    Session, command, mem_child_env, mem_child_env_for, permission_path, permission_path_for,
    prompt_on_stdin, prompt_on_stdin_for,
};
pub use decode::{DecodeError, Errors, decode};
pub use parse::{NO_COST, ParseError, Parsed, PythonError, parse};

use crate::platform::capture::run_captured;
use crate::platform::executables;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// `Raw`: the session's text and whether it timed out; `returncode` is the exit status (`None`: a signal, or killed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raw {
    pub stdout: String,
    pub timed_out: bool,
    pub returncode: Option<i32>,
}

/// Why a run failed: the process (spawn, unsafe launcher) or its output (strict decoding).
#[derive(Debug)]
pub enum RunError {
    Io(io::Error),
    Decode(DecodeError),
}

/// `run_raw`: run a session; a timeout returns the partial text with `timed_out`. `errors` is how invalid UTF-8
/// is read (`None` of Python is `Errors::Strict`).
///
/// # Errors
/// `RunError::Io` for an unsafe `.cmd` launcher or a spawn failure, `RunError::Decode` for strict invalid UTF-8
/// (after the session was reaped).
pub fn run_raw(
    cmd: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
    errors: Errors,
    clock: &dyn Fn() -> Instant,
) -> Result<Raw, RunError> {
    let (cmd, prompt) = prompt_on_stdin(cmd);
    executables::refuse_unsafe_script(&cmd).map_err(RunError::Io)?;
    let captured = run_captured(
        &cmd,
        cwd,
        env,
        prompt.as_deref().map(str::as_bytes),
        timeout,
        clock,
    )
    .map_err(RunError::Io)?;
    let stdout = decode(&captured.stdout, errors, !captured.timed_out).map_err(RunError::Decode)?;
    Ok(Raw {
        stdout,
        timed_out: captured.timed_out,
        returncode: captured.code,
    })
}
