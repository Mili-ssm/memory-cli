//! One model session of a run (`session` of `entry/settle.py`): the command line runs, the raw event stream goes to
//! the session's log file once it ended, then it is read: the result, its cost and its answer.

use super::Step;
use super::os;
use crate::driver::Stop;
use mem_core::files::spawn_error;
use mem_core::headless::{self, Errors, ParseError, Parsed, RunError, Session};
use mem_core::py::{self, PyError};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) const SESSION_TIMEOUT: Duration = Duration::from_secs(600);
/// Operational bound on a session's input, not a token limit.
pub(crate) const MAX_INPUT_BYTES: usize = 128 * 1024;
/// The rounding slack of a budget comparison.
pub(crate) const EPSILON: f64 = 1e-9;

/// `session_spec`: one Haiku session. Only `Read` exists and only inside `work`; no shell, no web, no write.
pub(crate) fn session_spec(
    claude: &str,
    work: &Path,
    brief: &str,
    settings: &Path,
    max_budget: f64,
) -> Session {
    Session {
        claude: claude.to_owned(),
        prompt: brief.to_owned(),
        model: "haiku".to_owned(),
        settings: settings.to_owned(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: Some(vec!["Read".to_owned()]),
        allowed: vec![format!("Read({}/**)", headless::permission_path(work))],
        disallowed: ["Bash", "WebSearch", "WebFetch"]
            .map(str::to_owned)
            .to_vec(),
        max_budget: Some(max_budget),
        agent: None,
    }
}

/// `session`: the raw stream goes to `log` once the session ended, then it is read.
pub(crate) fn run(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
    log: &Path,
) -> Step<Parsed> {
    let raw = start(cmd, work, env, timeout, Errors::Strict)?;
    fs::write(log, raw.as_bytes()).map_err(os(log))?;
    read(&raw)
}

/// `run_session` of the corroboration pass: no log file, and invalid UTF-8 is replaced.
pub(crate) fn ask(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
) -> Step<Parsed> {
    read(&start(cmd, work, env, timeout, Errors::Replace)?)
}

/// The session run to its end: what it wrote.
fn start(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
    errors: Errors,
) -> Step<String> {
    headless::run_raw(cmd, work, env, timeout, errors, &Instant::now)
        .map(|raw| raw.stdout)
        .map_err(|error| match error {
            RunError::Io(error) => {
                spawn_error(Path::new(cmd.first().map_or("", String::as_str)), &error)
            }
            RunError::Decode(error) => PyError::new("UnicodeDecodeError", error.to_string()),
        })
        .map_err(Stop::from)
}

/// The facts of a session's stream.
fn read(raw: &str) -> Step<Parsed> {
    headless::parse(raw)
        .map_err(|error| match error {
            ParseError::Raises(raised) => PyError::new(raised.class, raised.message),
            // Python reads what this port cannot (`NaN`, a lone surrogate, nesting past 128): see the report
            ParseError::OnlyPython => PyError::new(
                "ValueError",
                "the session output holds JSON this build does not read",
            ),
        })
        .map_err(Stop::from)
}

/// A session whose stream is not logged (a capture window): what it printed, decoded strictly.
///
/// # Errors
/// The session cannot be started or its output is no UTF-8.
pub(crate) fn raw(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
) -> Result<String, RunError> {
    headless::run_raw(cmd, work, env, timeout, Errors::Strict, &Instant::now).map(|raw| raw.stdout)
}

/// A session that ended, and why it did not run to its result when it did not.
pub(crate) struct Ended {
    pub parsed: Parsed,
    /// The stream as the session wrote it (what its log file holds).
    pub raw: String,
    /// A session that could not start (`cannot start claude: <OSError>`) or ran past its time
    /// (`time limit reached`): the run stops with this text, after it has counted the spend.
    pub failed: Option<String>,
}

/// `Run.session` of `research/pipeline.py`: like [`run`], but a start that fails or a timeout is an outcome and not
/// an error, and the log is written (empty for a start that failed) before the stream is read.
///
/// # Errors
/// An interrupt is pending once the session ended (nothing is written then), a log that
/// cannot be written, or a stream Python raises on.
pub(crate) fn run_until(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
    log: &Path,
) -> Step<Ended> {
    let ran = headless::run_raw(cmd, work, env, timeout, Errors::Strict, &Instant::now);
    crate::driver::uninterrupted()?;
    let (raw, failed) = match ran {
        Ok(raw) => {
            let failed = raw.timed_out.then(|| "time limit reached".to_owned());
            (raw.stdout, failed)
        }
        Err(RunError::Io(error)) => {
            let program = Path::new(cmd.first().map_or("", String::as_str));
            let why = spawn_error(program, &error).message;
            (String::new(), Some(format!("cannot start claude: {why}")))
        }
        Err(RunError::Decode(error)) => {
            return Err(PyError::new("UnicodeDecodeError", error.to_string()).into());
        }
    };
    fs::write(log, raw.as_bytes()).map_err(os(log))?;
    Ok(Ended {
        parsed: read(&raw)?,
        raw,
        failed,
    })
}

/// `' '.join(answer.split())[:200]`, or Python's `AttributeError` for an answer that is no text.
pub(crate) fn answer_line(answer: &Value) -> Step<String> {
    let kind = match answer {
        Value::String(text) => return Ok(py::squash(text).chars().take(200).collect()),
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        Value::Null => "NoneType",
    };
    Err(PyError::new(
        "AttributeError",
        format!("'{kind}' object has no attribute 'split'"),
    )
    .into())
}

/// A model's answer as text, for the Python method (`strip`) the caller calls on it: the `AttributeError` Python raises
/// for an answer that is no text.
pub(crate) fn answer_text<'a>(answer: &'a Value, method: &str) -> Step<&'a str> {
    if let Value::String(text) = answer {
        return Ok(text);
    }
    Err(PyError::new(
        "AttributeError",
        format!("'{}' object has no attribute '{method}'", type_name(answer)),
    )
    .into())
}

/// `type(value).__name__` of the Python value a JSON value becomes.
pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "str",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        Value::Null => "NoneType",
    }
}

/// `True` or `False`, as Python prints a flag.
pub(crate) fn python_bool(flag: bool) -> &'static str {
    if flag { "True" } else { "False" }
}

#[cfg(test)]
mod tool_tests {
    use super::session_spec;
    use mem_core::headless::permission_path;

    #[test]
    fn a_session_may_read_its_work_folder_and_run_no_shell() {
        let work = std::env::temp_dir().join("w");
        let spec = session_spec("claude", &work, "brief", &work.join("s.json"), 0.5);
        assert_eq!(spec.tools.as_deref(), Some(&["Read".to_owned()][..]));
        assert_eq!(
            spec.allowed,
            [format!("Read({}/**)", permission_path(&work))]
        );
        assert!(spec.disallowed.iter().any(|tool| tool == "Bash"));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::run;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// A session killed at its timeout still gives what it wrote, read as a session with no result and no cost: the
    /// caller then stops spending (`NO_COST`).
    #[test]
    fn a_session_past_its_timeout_is_killed_and_read_without_a_result() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let log = dir.path().join("session.jsonl");
        let env = HashMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
        let cmd = ["sh", "-c", "echo '{\"type\":\"system\"}'; sleep 30"].map(str::to_owned);
        let started = Instant::now();
        let parsed = run(&cmd, dir.path(), &env, Duration::from_millis(500), &log)
            .expect("the partial stream is read");
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the session was not killed"
        );
        assert!(!parsed.has_result && !parsed.cost_known);
        assert_eq!(
            std::fs::read_to_string(&log).expect("the log"),
            "{\"type\":\"system\"}\n"
        );
    }
}
