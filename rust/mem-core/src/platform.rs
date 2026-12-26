//! The seam between the engine and the operating system, ported from `memory_cli/core/platform/` and the modules
//! that sit on it. Nothing outside this module touches `rustix`, `CreateProcess` flags or `LockFileEx`. Each file
//! names the Python functions it mirrors; the behavior that differs per system is split with `cfg(unix)` /
//! `cfg(windows)` inside the file, and where Python tests fake the `WINDOWS` flag the Rust pure helper takes a
//! `windows: bool` so the same cases run on every system.
//!
//! - `files`: no-follow opens, link checks, `replace` with Windows retries (`platform/files.py`).
//! - `modes`: umask, mode bits, owner checks (`platform/modes.py`).
//! - `file_journal`: the private rollback journal of an interrupted file operation (`core/file_journal.py`).
//! - `locks`: `flock` / `LockFileEx` through `std::fs::File` locks (`platform/locks.py`).
//! - `safe_io`: bounded reads, atomic replace, appends (`core/safe_io.py`; the sandbox part is `sandbox`).
//! - `sandbox`: the refusal table of a sandboxed session (`core/safe_io.py` `sandbox_refusal`).
//! - `write_lock`: the memory write lock and `run_retrying` (`core/write_lock.py`).
//! - `executables`: PATH rules, `resolve`, launchers (`platform/executables.py`) and `find_claude`
//!   (`hooks/find_claude.py`).
//! - `processes`: detached children, tree kill, the parent's executable (`platform/processes.py`).
//! - `resolver`: the system name lookup of the `fetch-sources` transport (`getaddrinfo`; `research/web.py` `_resolve`).
//! - `terminal`: the width of the terminal on standard output (`os.get_terminal_size`).
//! - `text_mode`: Python's text-mode newline translation of `sys.stdout` / `sys.stderr` on Windows.
//! - `capture`: a detached child run to completion with its output captured, timeout and drain (`core/headless.py` `run_raw`).
//!
//! - `relay` (Unix): a child that stands in for an `exec`: signals reach it, its signal death is re-raised.
//!
//! Not ported: `catchable_signals` (signal handling is chosen with the first command that needs it).

pub mod capture;
pub mod executables;
pub mod file_journal;
pub mod files;
pub mod interrupt;
pub mod locks;
pub mod modes;
pub mod processes;
#[cfg(unix)]
pub mod relay;
pub mod resolver;
pub mod safe_io;
pub mod sandbox;
pub mod state_file;
pub mod store_write;
pub mod terminal;
pub mod text_mode;
pub mod write_lock;

/// An environment value that is not text, for tests: the bytes `ff fe` on Unix, an unpaired surrogate (the wide text
/// Windows keeps) on Windows. It covers the system the tests run on.
#[cfg(test)]
pub(crate) fn not_text() -> std::ffi::OsString {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, 0xfe])
    }
    #[cfg(windows)]
    {
        std::os::windows::ffi::OsStringExt::from_wide(&[0xd800])
    }
}

/// The system the engine runs on (`platform/system.py` `WINDOWS`).
pub const WINDOWS: bool = cfg!(windows);
/// `platform/system.py` `LINUX`.
pub const LINUX: bool = cfg!(target_os = "linux");
