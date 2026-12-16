//! The `pdftotext` child of `--text-only` (`_text_from_pdf`, `web.run_pdftotext`): Python's arguments, its 60 s
//! timeout, its reasons. PATH reaches the lookup as a parameter.

use super::folder::Source;
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer_unported};
use crate::platform::{capture, executables};
use crate::py::{self, PyError, repr::repr_str};
use std::path::Path;
use std::time::{Duration, Instant};

/// `web.PDFTOTEXT_ARGS`.
const ARGS: [&str; 3] = ["-q", "-enc", "UTF-8"];
const TIMEOUT: Duration = Duration::from_secs(60);

/// One conversion: the program and the two path arguments as Python's `str(Path)` words them.
pub(super) struct Job {
    program: String,
    pdf: String,
    pub(super) text: String,
}

/// How a conversion ended.
pub(super) enum Converted {
    /// `source.txt` was written; its word count.
    Words(usize),
    /// Nothing usable: the reason after `no text <note>:`.
    Reason(String),
    /// `source.txt` is not UTF-8, where Python dies with a traceback after the child has run.
    Unreadable(PyError),
}

/// `web.pdftotext_installed` and the arguments of the run; `None` when the tool is missing.
pub(super) fn job(env: &Env, source: &Source) -> Result<Option<Job>, Outcome> {
    if cfg!(windows) {
        return defer_unported("a PDF conversion on Windows");
    }
    if env.is_unreadable("PATH") {
        return defer_unported("a PATH that is not text");
    }
    let path = env.get("PATH").unwrap_or_default();
    let Some(program) = executables::resolve("pdftotext", Some(path), false) else {
        return Ok(None);
    };
    let text_of = |path: &Path| files::path_text(path);
    let words = (
        text_of(Path::new(&program)),
        text_of(&source.folder.join(&source.pdf)),
        text_of(&source.folder.join("source.txt")),
    );
    let (Some(program), Some(pdf), Some(text)) = words else {
        return defer_unported("a path Python words differently");
    };
    Ok(Some(Job { program, pdf, text }))
}

/// What a run that may download must settle before its first request: it cannot hand over once a page has been
/// fetched, so a conversion that would have to be handed over (Windows, a PATH that is not text, a store path Python
/// words differently) is judged now. `Ok` means [`job`] gives an answer for every PDF the run may fetch.
pub(super) fn ready(env: &Env, store: &Path) -> Result<(), Outcome> {
    if env.is_unreadable("PATH") {
        return defer_unported("a PATH that is not text");
    }
    let installed = executables::resolve(
        "pdftotext",
        Some(env.get("PATH").unwrap_or_default()),
        false,
    )
    .is_some();
    if cfg!(windows) && installed {
        return defer_unported("a PDF conversion on Windows");
    }
    if installed && files::path_text(store).is_none() {
        return defer_unported("a path Python words differently");
    }
    Ok(())
}

/// Whether two conversions write the same `source.txt`: the second would find the first's text, which only
/// Python's order shows. Paths equal ignoring case count as the same: `A` and `a` share a folder on a
/// case-insensitive filesystem.
pub(super) fn shares_a_text<'a>(mut texts: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = std::collections::HashSet::new();
    texts.any(|text| !seen.insert(text.to_lowercase()))
}

/// The `TimeoutExpired` text: `Command '[...]' timed out after 60 seconds`, the command as Python's list repr.
fn timeout_text(argv: &[String]) -> String {
    let items: Vec<String> = argv
        .iter()
        .map(|word| {
            let mut out = String::new();
            repr_str(&mut out, word);
            out
        })
        .collect();
    format!(
        "Command '[{}]' timed out after {} seconds",
        items.join(", "),
        TIMEOUT.as_secs()
    )
}

/// Runs the child: its exit code, or the reason after `pdftotext failed:` when it could not run or timed out
/// (`web.run_pdftotext`).
pub(super) fn run_child(job: &Job, env: &Env, cwd: &Path) -> Result<i32, String> {
    let mut argv = vec![job.program.clone()];
    argv.extend(ARGS.iter().map(|word| (*word).to_owned()));
    argv.extend([job.pdf.clone(), job.text.clone()]);
    let failed = |why: String| format!("pdftotext failed: {why}");
    let ran = capture::run_captured(&argv, cwd, env.vars(), None, TIMEOUT, &Instant::now);
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) => {
            return Err(failed(
                files::io_error(Path::new(&job.program), &error).message,
            ));
        }
    };
    if ran.timed_out {
        return Err(failed(timeout_text(&argv)));
    }
    Ok(ran
        .code
        .or_else(|| ran.signal.map(|signal| -signal))
        .unwrap_or(-1))
}

/// Runs the child as `_text_from_pdf` does: `Err` is the reason after `no text <note>:` (the child failed, timed
/// out or exited non-zero, which also removes the text it left).
pub(super) fn run(job: &Job, env: &Env, cwd: &Path) -> Result<(), String> {
    let code = run_child(job, env, cwd)?;
    if code != 0 {
        if let Err(error) = std::fs::remove_file(&job.text)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(files::io_error(Path::new(&job.text), &error).message);
        }
        return Err(format!("pdftotext failed with exit {code}"));
    }
    Ok(())
}

/// Runs the child and reads what it wrote, as `_folder_text_status` does.
pub(super) fn convert(job: &Job, env: &Env, cwd: &Path) -> Converted {
    if let Err(reason) = run(job, env, cwd) {
        return Converted::Reason(reason);
    }
    match std::fs::read(&job.text) {
        Err(error) => Converted::Reason(files::io_error(Path::new(&job.text), &error).message),
        Ok(bytes) => match files::decode_utf8(bytes) {
            Ok(text) => Converted::Words(py::word_count(&text)),
            Err(error) => Converted::Unreadable(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, shares_a_text, timeout_text};

    fn job(text: &str) -> Job {
        Job {
            program: "pdftotext".to_owned(),
            pdf: "x.pdf".to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn folders_that_differ_only_in_case_share_a_text() {
        let (a, lower, b) = (
            job("/s/.sources/A/source.txt"),
            job("/s/.sources/a/source.txt"),
            job("/s/.sources/b/source.txt"),
        );
        let texts = |jobs: [&Job; 2]| jobs.map(|job| job.text.clone());
        assert!(shares_a_text(
            texts([&a, &lower]).iter().map(String::as_str)
        ));
        assert!(!shares_a_text(texts([&a, &b]).iter().map(String::as_str)));
    }

    #[test]
    fn a_timeout_reads_as_pythons_timeout_expired() {
        let argv = ["/bin/pdftotext", "-q", "it's.pdf"].map(String::from);
        assert_eq!(
            timeout_text(&argv),
            "Command '['/bin/pdftotext', '-q', \"it's.pdf\"]' timed out after 60 seconds"
        );
    }
}
