//! The session text from Python, for the starts the native text cannot answer (`mem-py session-index --hook`).
//!
//! `hooks/session_index.py` runs the engine's `session_start` on a thread and stops waiting for it `TIME_LIMIT`
//! seconds after the hook started. Here the engine is a child of the binary: it gets the hook's input (already
//! decoded, as Python's handler has it) and the exports, and on a time-out its whole process group is killed
//! (`kill_tree`) without waiting for it.

use mem_core::config::Env;
use mem_core::platform::processes::kill_tree;
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What `mem session-index --hook` printed, `None` when it could not start, failed, or did not finish in `limit`.
pub(super) fn text(env: &Env, input: &str, limit: Duration) -> Option<Vec<u8>> {
    if limit.is_zero() {
        return None;
    }
    let deadline = Instant::now() + limit;
    let launcher = crate::fallback::launcher()?;
    let mut command = Command::new(launcher);
    command
        .args(["session-index", "--hook"])
        .env_clear()
        .envs(env.vars())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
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
    status.success().then_some(printed)
}

/// Kills the child's tree; neither the kill nor the exit is waited for: the hook answers now.
fn give_up(child: &mut Child) {
    let _ = kill_tree(child, true);
}

/// The exit status of `child`, polled until `deadline`; `None` when it still runs then.
fn wait_until(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
