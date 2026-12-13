//! The session on Codex (`codex_session` and `codex_pass.ask`): the same settling session through `codex exec`,
//! with the run folder as its whole sandbox and its home.

use super::plan::RunPlan;
use mem_core::files::io_error;
use mem_core::py::PyError;
use mem_core::runner::{self, NO_CODEX, auth, parse_codex};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// `CODEX_ADDENDUM`: Codex reads the `merge` row literally, so its brief says when a pair is no merge (ADR 0037).
pub(super) const ADDENDUM: &str = "Codex rule for the `merge` decision: if one claim states anything the other lacks (a detail, a condition, a workaround), the pair is not a merge: choose `nothing`, plus any qualifier it added.";

/// What `codex_pass.ask` gives back that a run uses.
pub(super) struct Done {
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
pub(super) fn ask(
    plan: &RunPlan,
    session: &mem_core::headless::Session,
    work: &Path,
    timeout: Duration,
) -> Result<Done, PyError> {
    let codex = runner::find_codex(&plan.process)
        .ok_or_else(|| PyError::new("FileNotFoundError", NO_CODEX))?;
    for sub in ["home", "xdg"] {
        let folder = work.join(sub);
        mem_core::platform::files::mkdir_private(&folder, false)
            .map_err(|error| io_error(&folder, &error))?;
    }
    let cmd = runner::codex_command(session, &codex, work, true)?;
    let raw = {
        let link = work.join("codex-home").join("auth.json");
        let ran = runner::codex_env(&plan.process, work)
            .map_err(|error| io_error(&link, &error))
            .and_then(|env| {
                runner::run_codex(&cmd, &session.prompt, work, &env, timeout, &Instant::now)
                    .map_err(|error| io_error(Path::new(&codex), &error))
            });
        // a refreshed token must not be lost, success or not; no credential copy outlives the run
        let _synced = auth::sync_auth(&plan.process, work);
        auth::drop_codex_home(&plan.process, work);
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
pub(super) fn write_log(log: &Path, done: &Done) -> std::io::Result<()> {
    fs::write(
        log,
        if done.has_result {
            done.raw.as_bytes()
        } else {
            b""
        },
    )
}
