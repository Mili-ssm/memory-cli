//! `mem hook post-compact` on either host: the port of `hooks/post_compact.py`. It checks the handoff block of the
//! compaction summary in the hook's input (`compact_log::check`), prints the mismatch lines and appends the hook log
//! line. Input that is not a JSON object is silent. The hook never fails.
//!
//! Python gives the check `TIME_LIMIT` seconds counted from the start of the hook and prints nothing after it; the
//! check here is bounded text work that ends in milliseconds, so the limit is not kept.
//!
//! Handed over before standard input is read (`needs_python`): Windows (its paths compare as Python's `PureWindowsPath`
//! does, which this port does not) and a current folder that is gone. After the read, an input Python reads differently
//! (`OnlyPython` JSON, a project folder spelled differently, a character class only Python knows) is forwarded to
//! `mem-py` as a child with the bytes on its stdin, before anything is written.

use super::payload;
use mem_core::config::Env;
use mem_core::platform::WINDOWS;
use mem_core::session::compact_log;
use std::time::Instant;

/// Why the call goes to Python after standard input is read.
pub(in crate::hooks) struct Forward;

/// Whether the call goes to Python before standard input is read.
pub(in crate::hooks) fn needs_python(windows: bool, current_dir_gone: bool) -> bool {
    windows || current_dir_gone
}

/// [`needs_python`] for this machine.
pub(in crate::hooks) fn needs_python_here() -> bool {
    needs_python(WINDOWS, std::env::current_dir().is_err())
}

/// What the hook prints for the raw input; appends the log line. `Err` writes nothing.
pub(super) fn output(env: &Env, raw: &[u8]) -> Result<Vec<u8>, Forward> {
    output_for_text(env, &payload::decode(raw))
}

/// [`output`] for the input text already decoded (`mem compact-log --hook` decodes it as `sys.stdin` does).
pub(in crate::hooks) fn output_for_text(env: &Env, text: &str) -> Result<Vec<u8>, Forward> {
    let started = Instant::now();
    let payload = payload::object(text).map_err(|_| Forward)?;
    let current = std::env::current_dir().map_err(|_| Forward)?;
    let cwd = payload::project_folder(payload.as_ref(), &current).ok_or(Forward)?;
    let data = payload.unwrap_or_default();
    let text = compact_log::check(&data, env, &cwd, started, true).map_err(|_| Forward)?;
    Ok(if text.is_empty() {
        Vec::new()
    } else {
        format!("{text}\n").into_bytes()
    })
}

#[cfg(test)]
mod tests {
    use super::needs_python;

    #[test]
    fn windows_and_a_gone_folder_go_to_python_first() {
        assert!(needs_python(true, false) && needs_python(false, true));
        assert!(!needs_python(false, false));
    }
}
