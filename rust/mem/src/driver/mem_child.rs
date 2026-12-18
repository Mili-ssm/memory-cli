//! The `mem` calls of a run (`mem_child.mem`): the sibling `mem` binary with the store as its working folder,
//! again while it exits busy on the write lock.

use super::jobs::truncate_failure;
use mem_core::platform::interrupt;
use mem_core::platform::write_lock::run_retrying;
use mem_core::py::{self, PyError};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;

/// A finished `mem` call; the texts as Python's `text=True, errors="replace"` reads them.
pub(crate) struct Done {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) struct Mem<'a> {
    pub exe: &'a Path,
    pub store: &'a Path,
    pub env: &'a HashMap<String, String>,
}

fn text(bytes: &[u8]) -> String {
    py::universal_newlines(&String::from_utf8_lossy(bytes))
}

impl Mem<'_> {
    fn once(&self, args: &[&str]) -> Option<Done> {
        let output = Command::new(PathBuf::from(self.exe))
            .args(args)
            .current_dir(self.store)
            .stdin(std::process::Stdio::inherit())
            .env_clear()
            .envs(self.env)
            .env("MEM_STORE", self.store)
            .output()
            .ok()?;
        Some(Done {
            // a call ended by a signal has no code; Python shows a negative one: any code but 0, 1 and 6 reads alike
            code: output.status.code().unwrap_or(-1),
            stdout: text(&output.stdout),
            stderr: text(&output.stderr),
        })
    }

    /// `mem_child.mem`: `args` is the argv after `mem`; `MEM_STORE` names the store, whatever `env` holds.
    ///
    /// # Errors
    /// `KeyboardInterrupt` once an interrupt is pending; `OSError: mem could not run` when the binary cannot start.
    pub(crate) fn call(&self, args: &[&str]) -> Result<Done, PyError> {
        self.call_unless(args, interrupt::check, sleep)
    }

    /// No child starts once `check` fails, a retry included. It is asked after the child too: Ctrl+C at a terminal
    /// reaches the child as well, and its exit is then no failure of the run.
    fn call_unless(
        &self,
        args: &[&str],
        check: impl Fn() -> std::io::Result<()>,
        pause: impl FnMut(std::time::Duration),
    ) -> Result<Done, PyError> {
        let once = || check().ok().and_then(|()| self.once(args));
        let done = run_retrying(once, |done| done.code, |_| {}, pause);
        check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))?;
        done.ok_or_else(|| PyError::new("OSError", "mem could not run"))
    }
}

/// `_problem`: `{what} failed: {(stderr or stdout).strip()[:150]}`.
#[must_use]
pub(crate) fn problem(done: &Done, what: &str) -> String {
    let said = if done.stderr.is_empty() {
        &done.stdout
    } else {
        &done.stderr
    };
    format!("{what} failed: {}", truncate_failure(py::strip(said)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::Mem;
    use mem_core::platform::interrupt;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::path::Path;

    /// A child that is busy (exit 6) and is interrupted: in its own run, or in the pause before the retry.
    #[test]
    fn an_interrupt_stops_the_retries_and_is_no_failure_of_the_child() {
        let env = HashMap::new();
        let folder = std::env::temp_dir();
        let mem = Mem {
            exe: Path::new("/bin/sh"),
            store: &folder,
            env: &env,
        };
        let (pauses, pending) = (Cell::new(0), Cell::new(false));
        let check = || {
            if pending.get() {
                Err(interrupt::error(2))
            } else {
                Ok(())
            }
        };
        let pause = |_| {
            pauses.set(pauses.get() + 1);
            pending.set(true);
        };
        let ended = mem.call_unless(&["-c", "exit 6"], check, pause);
        assert_eq!(
            ended.err().map(|error| error.name),
            Some("KeyboardInterrupt")
        );
        assert_eq!(pauses.get(), 1);

        let asked = Cell::new(0);
        let during = || {
            asked.set(asked.get() + 1);
            if asked.get() > 1 {
                Err(interrupt::error(2))
            } else {
                Ok(())
            }
        };
        let ended = mem.call_unless(&["-c", "exit 130"], during, |_| {});
        assert_eq!(
            ended.err().map(|error| error.name),
            Some("KeyboardInterrupt")
        );
    }
}
