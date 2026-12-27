//! The `pdftotext` child of `--text-only` (`_text_from_pdf`, `web.run_pdftotext`): Python's arguments, its 60 s
//! timeout, its reasons. PATH reaches the lookup as a parameter.

use super::folder::Source;
use crate::config::Env;
use crate::files;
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
    text: String,
}

/// How a conversion ended.
pub(super) enum Converted {
    /// `source.txt` was written; its word count.
    Words(usize),
    /// Nothing usable: the reason after `no text <note>:`.
    Reason(String),
    /// `source.txt` is not UTF-8.
    Unreadable(PyError),
}

/// `web.pdftotext_installed` and the arguments of the run; `None` when the tool is missing, `Err` when it cannot be
/// run on these paths.
pub(super) fn job(env: &Env, source: &Source) -> Result<Option<Job>, String> {
    if env.is_unreadable("PATH") {
        return Err("the PATH variable is not UTF-8 text".to_owned());
    }
    let path = env.get("PATH").unwrap_or_default();
    let Some(program) = executables::resolve("pdftotext", Some(path), false) else {
        return Ok(None);
    };
    let text_of = |path: &Path| {
        files::path_text(path)
            .or_else(|| path.to_str().map(str::to_owned))
            .ok_or("its path is not UTF-8 text")
    };
    Ok(Some(Job {
        program: text_of(Path::new(&program))?,
        pdf: text_of(&source.folder.join(&source.pdf))?,
        text: text_of(&source.folder.join("source.txt"))?,
    }))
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
    use super::timeout_text;

    #[test]
    fn a_timeout_reads_as_pythons_timeout_expired() {
        let argv = ["/bin/pdftotext", "-q", "it's.pdf"].map(String::from);
        assert_eq!(
            timeout_text(&argv),
            "Command '['/bin/pdftotext', '-q', \"it's.pdf\"]' timed out after 60 seconds"
        );
    }
}
