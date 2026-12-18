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
        // no new child once an interrupt is pending; the run unwinds and `start` tells it from a failure
        if let Err(error) = interrupt::check() {
            return Err(PyError::new("KeyboardInterrupt", error.to_string()));
        }
        run_retrying(|| self.once(args), |done| done.code, |_| {}, sleep)
            .ok_or_else(|| PyError::new("OSError", "mem could not run"))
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
