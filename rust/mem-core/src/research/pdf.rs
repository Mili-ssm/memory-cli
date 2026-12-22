//! A PDF to text through `pdftotext` (`web._pdf_text`): the bytes go to its standard input, no shell, UTF-8 out.
//!
//! The PDF comes from the web, so the reader is boxed in more than Python's: at most [`MAX_PAGES`] pages, standard
//! output capped at [`STDOUT_CAP`] and standard error at [`STDERR_CAP`] (the process tree is killed when either is
//! passed), a minimal environment, an empty folder as the working directory, and the time the caller has left.
//! Whatever goes wrong is `not checked`, never a partial text.

use super::page::PageError;
use crate::config::Env;
use crate::platform::capture::{self, Caps, Captured};
use crate::platform::executables;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `web.PDFTOTEXT_ARGS` and the two `-` of `_pdf_text`: standard input to standard output, UTF-8.
const ARGS: [&str; 5] = ["-q", "-enc", "UTF-8", "-", "-"];
/// The pages read (`-l`): a longer PDF is cut, not refused.
pub const MAX_PAGES: u32 = 200;
/// Most text kept of what the reader writes.
pub const STDOUT_CAP: usize = 16 * 1024 * 1024;
/// Most kept of its complaints.
pub const STDERR_CAP: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

/// An installed `pdftotext`.
#[derive(Debug)]
pub struct Pdftotext {
    /// The program and the words that lead its arguments.
    launch: Vec<String>,
}

/// `pdftotext_installed`: the tool found on the `PATH` of `env`; `None` when it is not there (or the `PATH` is not
/// text), so a PDF is then `not checked`.
#[must_use]
pub fn locate(env: &Env) -> Option<Pdftotext> {
    if env.is_unreadable("PATH") {
        return None;
    }
    let program = executables::resolve("pdftotext", env.get("PATH"), false)?;
    Some(Pdftotext {
        launch: vec![program],
    })
}

fn not_checked(why: &str) -> PageError {
    PageError::NotChecked(format!("not checked: pdf{why}"))
}

/// `bytes.strip()`: the ASCII white space at both ends.
fn is_blank(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c))
}

/// What the reader left: the text, or `not checked` for a timeout, too much output, a failure or no text.
fn outcome(done: &Captured) -> Result<String, PageError> {
    if done.timed_out {
        return Err(not_checked(" (TimeoutExpired)"));
    }
    if done.over_cap {
        return Err(not_checked(" (output too large)"));
    }
    if done.code != Some(0) || is_blank(&done.stdout) {
        return Err(not_checked(" unreadable"));
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

/// What the reader sees of the environment: nothing, but the system folder Windows programs need to start.
fn minimal_env() -> HashMap<String, String> {
    ["SystemRoot"]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)))
        .collect()
}

impl Pdftotext {
    /// The text of the PDF `raw`, within `time_left` (30 s at most); a failure to run, a timeout, too much output, a
    /// non-zero exit or an empty text is `not checked`.
    ///
    /// # Errors
    /// [`PageError::NotChecked`], worded as Python words it.
    pub fn read(&self, raw: &[u8], time_left: Duration) -> Result<String, PageError> {
        let limit = time_left.min(TIMEOUT);
        if limit.is_zero() {
            return Err(not_checked(" (TimeoutExpired)"));
        }
        let mut argv = self.launch.clone();
        argv.extend(["-l".to_owned(), MAX_PAGES.to_string()]);
        argv.extend(ARGS.map(str::to_owned));
        let empty = tempfile::tempdir().map_err(|_| not_checked(" (OSError)"))?;
        let caps = Caps {
            stdout: STDOUT_CAP,
            stderr: STDERR_CAP,
        };
        let done = capture::run_captured_capped(
            &argv,
            empty.path(),
            &minimal_env(),
            Some(raw),
            limit,
            &Instant::now,
            caps,
        )
        .map_err(|_| not_checked(" (OSError)"))?;
        outcome(&done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(code: Option<i32>, stdout: &[u8]) -> Captured {
        Captured {
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
            timed_out: false,
            over_cap: false,
            code,
            signal: None,
        }
    }

    #[test]
    fn only_a_clean_exit_with_text_is_text() {
        assert_eq!(outcome(&done(Some(0), b"hello\n")).unwrap(), "hello\n");
        for bad in [done(Some(1), b"x"), done(None, b"x"), done(Some(0), b" \n")] {
            assert_eq!(outcome(&bad), Err(not_checked(" unreadable")));
        }
        let flood = Captured {
            over_cap: true,
            ..done(None, b"x")
        };
        assert_eq!(outcome(&flood), Err(not_checked(" (output too large)")));
        let late = Captured {
            timed_out: true,
            ..done(None, b"x")
        };
        assert_eq!(outcome(&late), Err(not_checked(" (TimeoutExpired)")));
    }

    #[test]
    fn no_time_left_runs_nothing() {
        let reader = Pdftotext {
            launch: vec!["/nonexistent/never-run".to_owned()],
        };
        assert_eq!(
            reader.read(b"%PDF", Duration::ZERO),
            Err(not_checked(" (TimeoutExpired)"))
        );
    }
}

#[cfg(test)]
mod script_tests;
