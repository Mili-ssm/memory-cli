//! The driver binaries (`mem-settle`, ...): each is a Rust entry that for now defers every argv to the Python entry of
//! the same name, `<python> -P -m memory_cli --bin NAME ARGS`, with `MEM_IMPL=python` so `memory_cli/__main__.py`
//! runs that entry itself and does not hand the start back to this binary (no loop). Python checks
//! the clock pin, `MEM_REQUIRE_PROTOCOL` and everything else, so the binary behaves exactly as the Python entry did.
//!
//! The interpreter is the one the sibling `mem-py` names (`installation::interpreter`), else the `python` of the
//! installation this binary sits in (`python_of`), never one searched on `PATH`. The stub takes no decision from where
//! `memory_cli` is (`installation::install` does, for the native paths of `mem`): `python -m memory_cli` imports
//! whatever Python itself would, as the console script it replaces did.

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

use crate::{fallback, installation};
use mem_core::config::Env;
use mem_core::files::io_error;
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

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

const EXIT_FAILURE: i32 = 1;
const PYTHON: &str = if mem_core::platform::WINDOWS {
    "python.exe"
} else {
    "python"
};

/// The arguments after the interpreter: `-P -m memory_cli --bin NAME ARGS`.
fn python_args(entry: &str, args: &[OsString]) -> Vec<OsString> {
    ["-P", "-m", "memory_cli", "--bin", entry]
        .into_iter()
        .map(OsString::from)
        .chain(args.iter().cloned())
        .collect()
}

/// The `python` of the installation whose scripts folder holds `exe`: beside it (a virtual environment's `Scripts`
/// or `bin`), and on Windows also one folder up (a global install keeps `python.exe` in the prefix, its scripts in
/// `<prefix>\Scripts`).
fn python_of(exe: &Path, windows: bool) -> Option<PathBuf> {
    let scripts = exe.parent()?;
    let prefix = scripts.parent().filter(|_| windows);
    [Some(scripts), prefix]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(PYTHON))
        .find(|python| python.is_file())
}

/// The interpreter of this installation: `mem-py`'s, else the `python` of the folder this binary sits in.
fn interpreter(env: &Env) -> Option<PathBuf> {
    installation::interpreter(env)
        .or_else(|| python_of(&std::env::current_exe().ok()?, mem_core::platform::WINDOWS))
}

/// The command that runs the Python entry `entry`, or `None` without an interpreter.
fn python_command(entry: &str, args: &[OsString]) -> Option<Command> {
    let Some(python) = interpreter(&Env::from_process()) else {
        eprintln!("{entry}: cannot find the Python of this installation");
        return None;
    };
    let mut command = Command::new(python);
    command
        .args(python_args(entry, args))
        .env("MEM_IMPL", "python");
    Some(command)
}

/// Ends the process like the Python entry `entry` would with `args`: the code to exit with (on Unix a start that
/// worked does not return).
#[must_use]
pub fn defer_to_python(entry: &str, args: &[OsString]) -> i32 {
    python_command(entry, args).map_or(EXIT_FAILURE, |command| {
        fallback::run_command(entry, command, None)
    })
}

/// [`defer_to_python`] for a run that has already read its standard input: Python gets the same bytes.
pub(crate) fn defer_with_input(entry: &str, args: &[OsString], input: &[u8]) -> i32 {
    python_command(entry, args).map_or(EXIT_FAILURE, |command| {
        fallback::run_command(entry, command, Some(input))
    })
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
    let (name, answered) = match entry.to_str()? {
        "mem-capture" => ("mem-capture", capture::answer(rest, env)),
        "mem-auto" => ("mem-auto", auto::answer(rest, env)),
        "mem-settle" => ("mem-settle", settle::answer(rest, env)),
        _ => return None,
    };
    Some(answered.unwrap_or_else(|| defer_to_python(name, rest)))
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
/// executable, for an entry only once it is registered. `MEM_IMPL=python` means Python, as
/// `resources.sibling_binary`.
#[must_use]
pub fn native_binary(entry: Option<&str>, env: &Env) -> Option<PathBuf> {
    if env.get_exact("MEM_IMPL") == Some("python") {
        return None;
    }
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
/// binary once it is registered, else its Python entry (`resources.mem_command`). Nothing is waited on and a
/// failure to start is ignored.
#[expect(
    clippy::implicit_hasher,
    reason = "the map is the child's environment as `env::child_env` takes it"
)]
pub fn start_entry(entry: &str, args: &[&str], vars: HashMap<String, String>) {
    let named = Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let package = env::package_of(&named).unwrap_or(env::Package::Absent);
    let child = env::child_env(vars, package.parent());
    if let Some(binary) = native_binary(Some(entry), &named) {
        mem_child::start_detached(&binary, args, &child);
    } else if let Some(python) = interpreter(&named) {
        let mut all = vec!["-P", "-m", "memory_cli", "--bin", entry];
        all.extend(args);
        mem_child::start_detached(&python, &all, &child);
    }
}

#[cfg(test)]
mod tests {
    use super::{PYTHON, python_args, python_of};
    use std::ffi::OsString;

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

    #[test]
    fn the_python_entry_gets_the_whole_argv_after_its_name() {
        let args = [OsString::from("run"), OsString::from("--minutes=0")];
        let got = python_args("mem-settle", &args);
        assert_eq!(
            got,
            [
                "-P",
                "-m",
                "memory_cli",
                "--bin",
                "mem-settle",
                "run",
                "--minutes=0"
            ]
        );
        assert_eq!(python_args("mem-settle", &[]).len(), 5);
    }

    #[test]
    fn the_python_is_beside_the_binary_or_on_windows_one_folder_up() {
        let dir = tempfile::tempdir().expect("temp dir");
        let scripts = dir.path().join("Scripts");
        std::fs::create_dir(&scripts).expect("scripts");
        let exe = scripts.join("mem-settle");
        assert_eq!(python_of(&exe, true), None);
        std::fs::write(dir.path().join(PYTHON), "").expect("prefix python");
        assert_eq!(python_of(&exe, true), Some(dir.path().join(PYTHON)));
        assert_eq!(
            python_of(&exe, false),
            None,
            "only Windows keeps it in the prefix"
        );
        std::fs::write(scripts.join(PYTHON), "").expect("venv python");
        assert_eq!(
            python_of(&exe, true),
            Some(scripts.join(PYTHON)),
            "beside wins"
        );
        assert_eq!(python_of(&exe, false), Some(scripts.join(PYTHON)));
    }
}
