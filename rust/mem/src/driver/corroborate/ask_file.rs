//! One session that answers in a file (`_ask`): the brief filled in, the session in a folder of its own, the answer
//! read back.

use super::ask::{Answer, read_object, run_on};
use super::journal::write_private;
use crate::driver::{Step, os};
use mem_core::corroborate::{SessionLimits, Spend, session_spec};
use mem_core::headless::Session;
use mem_core::platform::files::mkdir_private;
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::runner::{NO_CODEX, Runner};
use std::collections::HashMap;
use std::path::Path;

/// What one call asks: the brief template, the text for the session, the template's name for that text and the name
/// of the file the session writes.
#[derive(Debug, Clone, Copy)]
pub struct AskJob<'a> {
    pub template: &'a str,
    pub text: &'a str,
    pub text_key: &'a str,
    pub out_name: &'a str,
}

/// How one [`ask`] ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    /// The JSON the session wrote; `None` when it failed or wrote none. Its shape is the caller's to check.
    pub payload: Option<PyValue>,
    pub cost: f64,
    /// The session ended with a result and no error.
    pub ok: bool,
    /// `: <why>` of a failure with a reason, else empty.
    pub why: String,
}

fn failed(why: String) -> Asked {
    Asked {
        payload: None,
        cost: 0.0,
        ok: false,
        why,
    }
}

/// `template.format(**{key: input}, out=out)`: `{{` and `}}` are braces.
pub(super) fn filled(template: &str, values: &[(&str, &Path)]) -> Step<String> {
    let template = py::universal_newlines(template);
    let mut rest = template.as_str();
    let mut out = String::new();
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let brace = &rest[at..=at];
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix(brace) {
            out.push_str(brace);
            rest = after;
            continue;
        }
        let Some((name, after)) = rest.split_once('}').filter(|_| brace == "{") else {
            return Err(PyError::new("ValueError", "a single brace in a brief"));
        };
        let (_, value) = values
            .iter()
            .find(|(known, _)| *known == name)
            .ok_or_else(|| PyError::new("KeyError", py::repr(name)))?;
        out.push_str(&value.to_string_lossy());
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

/// One session in the folder `scratch/name`, on the runner of `spend`; `process` is this process's environment. A
/// Codex spend at its token cap starts none.
///
/// A session that ends in an error is a failed answer that says why, never an error of the call.
///
/// # Errors
/// `KeyboardInterrupt`; the session's folder or input that cannot be written.
pub fn ask<S: std::hash::BuildHasher>(
    claude: &str,
    scratch: &Path,
    name: &str,
    limits: SessionLimits<'_>,
    job: AskJob<'_>,
    spend: &mut Spend,
    process: &HashMap<String, String, S>,
) -> Result<Asked, PyError> {
    let env: HashMap<String, String> = process
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    ask_with(
        claude,
        scratch,
        name,
        limits,
        job,
        spend,
        &env,
        |spend, work, spec, out| run_on(spend, &env, work, spec, Some(out)),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "`ask` and the session it runs, which a test replaces"
)]
fn ask_with(
    claude: &str,
    scratch: &Path,
    name: &str,
    limits: SessionLimits<'_>,
    job: AskJob<'_>,
    spend: &mut Spend,
    process: &HashMap<String, String>,
    session: impl FnOnce(&mut Spend, &Path, &Session, &Path) -> Result<Answer, PyError>,
) -> Result<Asked, PyError> {
    if spend.spent_up(process) {
        return Ok(failed(format!(
            ": {} tokens reached the token cap",
            spend.tokens
        )));
    }
    let work = scratch.join(name);
    mkdir_private(&work, false).map_err(os(&work))?;
    let input = work.join("input.txt");
    write_private(&input, job.text.as_bytes()).map_err(os(&input))?;
    let out = work.join(job.out_name);
    let brief = filled(job.template, &[(job.text_key, &input), ("out", &out)])?;
    let spec = session_spec(
        claude,
        &work,
        &brief,
        &scratch.join("settings.json"),
        limits,
    );
    let done = match session(spend, &work, &spec, &out) {
        Ok(done) => done,
        Err(error) if error.name == "KeyboardInterrupt" => return Err(error),
        // Python catches `OSError`; its other errors are outputs it reads and this build may not
        Err(error) => {
            let why = if spend.runner == Runner::Codex && error.name == "FileNotFoundError" {
                NO_CODEX
            } else {
                error.message.as_str()
            };
            return Ok(failed(format!(": {why}")));
        }
    };
    let ok = done.has_result && !done.error;
    Ok(Asked {
        payload: ok.then(|| read_object(&out)).flatten(),
        cost: if done.has_result { done.cost } else { 0.0 },
        ok,
        why: done.because,
    })
}

#[cfg(test)]
mod tests;
