//! One model session of a run (`session` of `entry/settle.py`): the command line runs, the raw event stream goes to
//! the session's log file once it ended, then it is read: the result, its cost and its answer.

use super::Step;
use super::os;
use mem_core::files::io_error;
use mem_core::headless::{self, Errors, ParseError, Parsed, RunError};
use mem_core::py::{self, PyError};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// `session`: the raw stream goes to `log` once the session ended, then it is read.
pub(crate) fn run(
    cmd: &[String],
    work: &Path,
    env: &HashMap<String, String>,
    timeout: Duration,
    log: &Path,
) -> Step<Parsed> {
    let raw = headless::run_raw(cmd, work, env, timeout, Errors::Strict, &Instant::now).map_err(
        |error| match error {
            RunError::Io(error) => {
                io_error(Path::new(cmd.first().map_or("", String::as_str)), &error)
            }
            RunError::Decode(error) => PyError::new("UnicodeDecodeError", error.to_string()),
        },
    )?;
    fs::write(log, raw.stdout.as_bytes()).map_err(os(log))?;
    headless::parse(&raw.stdout).map_err(|error| match error {
        ParseError::Raises(raised) => PyError::new(raised.class, raised.message),
        // Python reads what this port cannot (`NaN`, a lone surrogate, nesting past 128): see the report
        ParseError::OnlyPython => PyError::new(
            "ValueError",
            "the session output holds JSON this build does not read",
        ),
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
    ))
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
    ))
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
