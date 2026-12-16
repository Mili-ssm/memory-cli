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

/// Whether two conversions write the same `source.txt`: the second would find the first's text, which only
/// Python's order shows. Paths equal ignoring case count as the same: `A` and `a` share a folder on a
/// case-insensitive filesystem.
pub(super) fn shares_a_text<'a>(mut jobs: impl Iterator<Item = &'a Job>) -> bool {
    let mut seen = std::collections::HashSet::new();
    jobs.any(|job| !seen.insert(job.text.to_lowercase()))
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

/// Runs the child and reads what it wrote, as `_text_from_pdf` and `_folder_text_status` do.
pub(super) fn convert(job: &Job, env: &Env, cwd: &Path) -> Converted {
    let mut argv = vec![job.program.clone()];
    argv.extend(ARGS.iter().map(|word| (*word).to_owned()));
    argv.extend([job.pdf.clone(), job.text.clone()]);
    let failed = |why: String| Converted::Reason(format!("pdftotext failed: {why}"));
    let ran = capture::run_captured(&argv, cwd, env.vars(), None, TIMEOUT, &Instant::now);
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) => return failed(files::io_error(Path::new(&job.program), &error).message),
    };
    if ran.timed_out {
        return failed(timeout_text(&argv));
    }
    let code = ran.code.or_else(|| ran.signal.map(|signal| -signal));
    if code != Some(0) {
        if let Err(error) = std::fs::remove_file(&job.text)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Converted::Reason(files::io_error(Path::new(&job.text), &error).message);
        }
        return Converted::Reason(format!("pdftotext failed with exit {}", code.unwrap_or(-1)));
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
        assert!(shares_a_text([&a, &lower].into_iter()));
        assert!(!shares_a_text([&a, &b].into_iter()));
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
