//! The driver binaries (`mem-settle`, ...) and what starts them.

pub mod auto;
pub mod capture;
mod codex;
pub mod corroborate;
mod env;
pub mod integrate;
mod jobs;
mod mem_child;
mod paths;
pub mod research;
mod run;
mod self_check;
mod session;
pub mod settle;
pub mod split;
mod start;
pub mod synthesize;

use mem_core::config::Env;
use mem_core::files::io_error;
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Why a driver step ends its run early.
#[derive(Debug)]
pub enum Stop {
    /// An interrupt, with its signal.
    Interrupted(i32),
    /// The run will not go on, with the reason it reports: a refusal, or an end by its own rules (budget spent, time
    /// limit reached).
    Refused(String),
    /// A program a session needs is not installed: what to say of it.
    Missing(&'static str),
    /// The Python exception the run records as the failure.
    Failed(PyError),
}

/// What a driver step gives back.
pub type Step<T> = Result<T, Stop>;

impl From<PyError> for Stop {
    fn from(error: PyError) -> Self {
        Self::Failed(error)
    }
}

pub(crate) const INTERRUPT_NAME: &str = "KeyboardInterrupt";

impl Stop {
    /// The stop as the exception a status line or a log names.
    #[must_use]
    pub fn error(&self) -> PyError {
        match self {
            Self::Interrupted(signal) => {
                PyError::new(INTERRUPT_NAME, interrupt::error(*signal).to_string())
            }
            Self::Refused(why) => PyError::new("RuntimeError", why.clone()),
            Self::Missing(why) => PyError::new("FileNotFoundError", *why),
            Self::Failed(error) => error.clone(),
        }
    }

    /// [`PyError::text`] of [`Stop::error`].
    #[must_use]
    pub fn text(&self) -> String {
        self.error().text()
    }
}

/// The stop of a pending interrupt, asked before the next thing starts.
pub(crate) fn uninterrupted() -> Step<()> {
    interrupt::requested().map_or(Ok(()), |signal| Err(Stop::Interrupted(signal)))
}

/// An I/O error on `path` as the `OSError` Python raises for it.
pub(crate) fn os(path: &Path) -> impl Fn(std::io::Error) -> PyError + '_ {
    move |error| io_error(path, &error)
}

/// The exit code of a refusal: a form or a store the driver does not take.
pub(crate) const EXIT_USAGE: i32 = 2;

/// `<name>: <message>` on stderr, and the exit code of a refusal.
pub(crate) fn refuse(name: &str, message: &str) -> i32 {
    mem_core::platform::text_mode::write_stderr(&format!("{name}: {message}\n"));
    EXIT_USAGE
}

/// The first word that makes `mem` run another entry of its own: the hooks start it where that entry's binary is not
/// beside the one running.
pub const SELF_ENTRY: &str = "__entry";

/// `mem __entry ENTRY ARGS...`: the exit code of the background entry `ENTRY`, as its own binary ends; `None` for any
/// other command line.
#[must_use]
pub fn run_entry(args: &[OsString], env: &Env) -> Option<i32> {
    let [first, entry, rest @ ..] = args else {
        return None;
    };
    if first != SELF_ENTRY {
        return None;
    }
    let answered = match entry.to_str()? {
        "mem-capture" => capture::answer(rest, env),
        "mem-auto" => auto::answer(rest, env),
        "mem-settle" => settle::answer(rest, env),
        _ => return None,
    };
    Some(answered)
}

/// The entries this installation ships as native binaries (`resources.NATIVE_ENTRIES`).
const NATIVE_ENTRIES: [&str; 7] = [
    "mem-settle",
    "mem-synthesize",
    "mem-research",
    "mem-integrate",
    "mem-auto",
    "mem-capture",
    "mem-corroborate",
];

/// The native binary of this installation for a start of `entry` (`None` for `mem` itself): the file beside this
/// executable, for an entry only once it is registered.
#[must_use]
pub fn native_binary(entry: Option<&str>) -> Option<PathBuf> {
    let name = match entry {
        Some(entry) if NATIVE_ENTRIES.contains(&entry) => entry,
        Some(_) => return None,
        None => "mem",
    };
    let file = if mem_core::platform::WINDOWS {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let found = std::env::current_exe().ok()?.parent()?.join(file);
    found.is_file().then_some(found)
}

/// Starts the entry `entry` of this installation detached, under the environment `vars` of this run: its native
/// binary, else `mem __entry` (`resources.mem_command`). Nothing is waited on and a failure to start is ignored.
#[expect(
    clippy::implicit_hasher,
    reason = "the map is the child's environment as `env::child_env` takes it"
)]
pub fn start_entry(entry: &str, args: &[&str], vars: HashMap<String, String>) {
    let child = env::child_env(vars);
    if let Some(binary) = native_binary(Some(entry)) {
        mem_child::start_detached(&binary, args, &child);
    } else if let Some(mem) = env::sibling_mem() {
        let mut all = vec![SELF_ENTRY, entry];
        all.extend(args);
        mem_child::start_detached(&mem, &all, &child);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_native_entries_are_the_ones_python_names() {
        let python = include_str!("../../../memory_cli/core/resources.py");
        let set = python
            .split_once("\nNATIVE_ENTRIES = frozenset({")
            .and_then(|(_, rest)| rest.split_once("})"))
            .expect("the list")
            .0;
        let names: Vec<&str> = set.split('"').skip(1).step_by(2).collect();
        let mut here = super::NATIVE_ENTRIES.to_vec();
        here.sort_unstable();
        let mut there = names.clone();
        there.sort_unstable();
        assert_eq!(here, there);
    }
}
