//! A session on Codex (`codex_session` and `codex_pass.ask`): a session through `codex exec`, with the run folder as
//! its whole sandbox and its home.

use super::refuse;
use crate::driver::Step;
use crate::driver::Stop;
use mem_core::config::{self, Env};
use mem_core::files::{io_error, spawn_error};
use mem_core::platform::text_mode;
use mem_core::py::PyError;
use mem_core::runner::{self, NO_CODEX, Runner, auth, parse_codex};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// What `codex_pass.ask` gives back that a run uses.
pub(crate) struct Done {
    pub has_result: bool,
    pub tokens: i64,
    /// `: <why>` of a session without a result, else empty (`codex_pass.reason`).
    pub reason: String,
    /// The raw event stream, kept for the log of a session that had a result.
    pub raw: String,
}

/// `codex_pass.ask` for a session that writes in `work`.
///
/// # Errors
/// What Python raises: no binary, a folder, link or spawn failure, an event Python cannot read.
pub(crate) fn ask(
    process: &HashMap<String, String>,
    session: &mem_core::headless::Session,
    work: &Path,
    timeout: Duration,
) -> Step<Done> {
    let codex = runner::find_codex(process).ok_or(Stop::Missing(NO_CODEX))?;
    for sub in ["home", "xdg"] {
        let folder = work.join(sub);
        mem_core::platform::files::mkdir_private(&folder, false)
            .map_err(|error| io_error(&folder, &error))?;
    }
    let cmd = runner::codex_command(session, &codex, work, true)?;
    let raw = {
        let link = work.join("codex-home").join("auth.json");
        let ran = runner::codex_env(process, work)
            .map_err(|error| io_error(&link, &error))
            .and_then(|env| {
                runner::run_codex(&cmd, &session.prompt, work, &env, timeout, &Instant::now)
                    .map_err(|error| spawn_error(Path::new(&codex), &error))
            });
        // a refreshed token must not be lost, success or not; no credential copy outlives the run
        let _synced = auth::sync_auth(process, work);
        auth::drop_codex_home(process, work);
        ran?
    };
    let out = parse_codex(&raw.stdout, raw.returncode, raw.stderr, raw.timed_out)?;
    Ok(Done {
        has_result: out.has_result,
        tokens: out.tokens,
        reason: if out.error.is_empty() {
            String::new()
        } else {
            format!(": {}", out.error)
        },
        raw: raw.stdout,
    })
}

/// `log.write_text(done["raw"] if done["has_result"] else "")`.
pub(crate) fn write_log(log: &Path, done: &Done) -> std::io::Result<()> {
    fs::write(
        log,
        if done.has_result {
            done.raw.as_bytes()
        } else {
            b""
        },
    )
}

/// `codex_pass.refuse_codex` with its default reason: for a pass that stays on Claude. An explicit `codex` (the
/// pass's own `--runner`) prints the refusal and gives the exit code to end with; an explicit `claude` ends the
/// question; a `codex` that only comes from a default (`MEM_RUNNER`, the `runner` config file, `MEM_RUNNER_OPTION`)
/// is ignored with one line on stderr; a malformed default is ignored silently.
#[must_use]
pub(crate) fn refuse_codex(pass: &str, explicit: Option<&str>, env: &Env) -> Option<i32> {
    refuse_codex_because(
        pass,
        explicit,
        env,
        "Codex cannot remove the shell from this step",
    )
}

/// [`refuse_codex`] with the pass's own reason (`codex_pass.WHY_INTEGRATE`).
#[must_use]
pub(crate) fn refuse_codex_because(
    pass: &str,
    explicit: Option<&str>,
    env: &Env,
    why: &str,
) -> Option<i32> {
    match explicit {
        Some("codex") => Some(refuse(
            pass,
            &format!(
                "runs on Claude only (ADR 0037: {why}); set runner=claude or pass --runner claude"
            ),
        )),
        Some("claude") => None,
        _ => {
            let line = config::config_line(env, "runner");
            let chosen = runner::resolve(&[
                (
                    "MEM_RUNNER",
                    env.get_exact("MEM_RUNNER").unwrap_or_default(),
                ),
                (
                    "the runner config file",
                    line.as_deref().unwrap_or_default(),
                ),
                (
                    "MEM_RUNNER_OPTION",
                    env.get_exact("MEM_RUNNER_OPTION").unwrap_or_default(),
                ),
            ]);
            if chosen == Ok(Runner::Codex) {
                text_mode::write_stderr(&format!(
                    "{pass}: the default runner codex is ignored for this pass; it runs on Claude (ADR 0037)\n"
                ));
            }
            None
        }
    }
}
