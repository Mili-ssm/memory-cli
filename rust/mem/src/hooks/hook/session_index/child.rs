//! The session text from Python, for the starts the native text cannot answer (`mem-py session-index --hook`).
//!
//! `hooks/session_index.py` runs the engine's `session_start` on a thread and stops waiting for it `TIME_LIMIT`
//! seconds after the hook started. Here the engine is a child of the binary: it gets the hook's input (already
//! decoded, as Python's handler has it) and the exports, and on a time-out its whole process group is killed
//! (`kill_tree`) without waiting for it.

use super::super::detached::wait_until;
use mem_core::config::Env;
use mem_core::platform::WINDOWS;
use mem_core::platform::processes::kill_tree;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What `mem session-index --hook` printed, `None` when it could not start, failed, or did not finish in `limit`.
pub(super) fn text(env: &Env, input: &str, limit: Duration) -> Option<Vec<u8>> {
    if limit.is_zero() {
        return None;
    }
    let deadline = Instant::now() + limit;
    let launcher = mem::fallback::launcher()?;
    let mut command = Command::new(launcher);
    command
        .args(["session-index", "--hook"])
        .env_clear()
        .envs(env.vars())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if WINDOWS && env.get_exact("PYTHONUTF8").is_none() {
        command.env("PYTHONUTF8", "1"); // the input and the text are UTF-8 whatever the console code page
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0); // a group to kill whole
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
        give_up(&mut child);
        return None;
    };
    let Some(status) = wait_until(&mut child, deadline) else {
        give_up(&mut child);
        return None;
    };
    status.success().then(|| lines_of(printed))
}

/// What Python printed in text mode, with the line ends the hook writes (`\n`; Windows text mode wrote `\r\n`).
fn lines_of(printed: Vec<u8>) -> Vec<u8> {
    match String::from_utf8(printed) {
        Ok(text) if WINDOWS => text.replace("\r\n", "\n").into_bytes(),
        Ok(text) => text.into_bytes(),
        Err(raw) => raw.into_bytes(),
    }
}

/// Kills the child's tree; neither the kill nor the exit is waited for: the hook answers now.
fn give_up(child: &mut Child) {
    let _ = kill_tree(child, true);
}
