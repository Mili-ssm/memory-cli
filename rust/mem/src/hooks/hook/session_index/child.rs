//! The session text from Python, for the starts the native text cannot answer (`mem-py session-index --hook`).
//!
//! `hooks/session_index.py` runs the engine's `session_start` on a thread and stops waiting for it `TIME_LIMIT`
//! seconds after the hook started. Here the engine is a child of the binary: it gets the hook's input (already
//! decoded, as Python's handler has it) and the exports, and on a time-out it is killed without waiting for it.

use mem_core::config::Env;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// What `mem session-index --hook` printed, `None` when it could not start, failed, or did not finish in `limit`.
pub(super) fn text(env: &Env, input: &str, limit: Duration) -> Option<Vec<u8>> {
    if limit.is_zero() {
        return None;
    }
    let launcher = crate::fallback::launcher()?;
    let mut command = Command::new(launcher);
    command
        .args(["session-index", "--hook"])
        .env_clear()
        .envs(env.vars())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let (stdin, stdout) = (child.stdin.take()?, child.stdout.take()?);
    let input = input.as_bytes().to_vec();
    // a thread feeds and another collects: the child reads at its own pace and the wait stays bounded
    std::thread::spawn(move || {
        let mut stdin = stdin;
        let _ = stdin.write_all(&input);
    });
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let mut printed = Vec::new();
        let _ = stdout.take(1 << 24).read_to_end(&mut printed);
        let _ = done.send(printed);
    });
    let Ok(printed) = finished.recv_timeout(limit) else {
        let _ = child.kill(); // not waited for: the hook answers now
        return None;
    };
    child
        .wait()
        .ok()
        .filter(std::process::ExitStatus::success)
        .map(|_| printed)
}
