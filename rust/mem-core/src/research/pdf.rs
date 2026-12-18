//! A PDF to text through `pdftotext` (`web._pdf_text`): the bytes go to its standard input, no shell, UTF-8 out.

use super::page::PageError;
use crate::config::Env;
use crate::platform::{capture, executables};
use std::path::Path;
use std::time::{Duration, Instant};

/// `web.PDFTOTEXT_ARGS` and the two `-` of `_pdf_text`: standard input to standard output, UTF-8.
const ARGS: [&str; 5] = ["-q", "-enc", "UTF-8", "-", "-"];
const TIMEOUT: Duration = Duration::from_secs(30);

/// An installed `pdftotext` and the environment it runs in.
#[derive(Debug)]
pub struct Pdftotext<'e> {
    program: String,
    env: &'e Env,
}

/// `pdftotext_installed`: the tool found on the `PATH` of `env`; `None` when it is not there (or the `PATH` is not
/// text), so a PDF is then `not checked`.
#[must_use]
pub fn locate(env: &Env) -> Option<Pdftotext<'_>> {
    if env.is_unreadable("PATH") {
        return None;
    }
    let program = executables::resolve("pdftotext", env.get("PATH"), false)?;
    Some(Pdftotext { program, env })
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

impl Pdftotext<'_> {
    /// The text of the PDF `raw`; a failure to run, a timeout, a non-zero exit or an empty text is `not checked`.
    ///
    /// # Errors
    /// [`PageError::NotChecked`], worded as Python words it.
    pub fn read(&self, raw: &[u8]) -> Result<String, PageError> {
        let mut argv = vec![self.program.clone()];
        argv.extend(ARGS.map(str::to_owned));
        let done = capture::run_captured(
            &argv,
            Path::new("."),
            self.env.vars(),
            Some(raw),
            TIMEOUT,
            &Instant::now,
        )
        .map_err(|_| not_checked(" (OSError)"))?;
        if done.timed_out {
            return Err(not_checked(" (TimeoutExpired)"));
        }
        if done.code != Some(0) || is_blank(&done.stdout) {
            return Err(not_checked(" unreadable"));
        }
        Ok(String::from_utf8_lossy(&done.stdout).into_owned())
    }
}
