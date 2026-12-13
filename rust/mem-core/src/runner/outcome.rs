//! `runner.parse_codex`: the JSON-lines events of `codex exec --json` as one result.

use crate::py::{self, PyError, json::parse};
use serde_json::{Map, Value};

/// What a Codex session gave: a usable answer, the tokens it billed, and why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub has_result: bool,
    pub tokens: i64,
    /// Non-empty exactly when `has_result` is false.
    pub error: String,
}

#[derive(Default)]
struct Tally {
    has_text: bool,
    tokens: i64,
    completed: bool,
    errors: Vec<String>,
}

/// Python truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
    }
}

/// `_count`: the integers (a `bool` is one) under `names`.
fn count(usage: Option<&Value>, names: [&str; 2]) -> i64 {
    let Some(Value::Object(usage)) = usage else {
        return 0;
    };
    names
        .iter()
        .filter_map(|name| match usage.get(*name) {
            Some(Value::Bool(flag)) => Some(i64::from(*flag)),
            Some(Value::Number(n)) if !n.is_f64() => Some(
                n.as_i64()
                    .unwrap_or_else(|| i64::try_from(n.as_u64().unwrap_or(0)).unwrap_or(i64::MAX)),
            ),
            _ => None,
        })
        .sum()
}

impl Tally {
    /// `_Tally.add`; a `type` that is a list or object is the `TypeError` of a set lookup.
    fn add(&mut self, event: &Map<String, Value>) -> Result<(), PyError> {
        let item = match event.get("item") {
            Some(Value::Object(item)) => Some(item),
            _ => None,
        };
        match event.get("type") {
            Some(Value::String(kind)) => match kind.as_str() {
                "item.completed" => {
                    if item.and_then(|item| item.get("type")) == Some(&Value::from("agent_message"))
                    {
                        self.has_text = truthy(item.and_then(|item| item.get("text")));
                    }
                }
                "turn.completed" => {
                    self.completed = true;
                    self.tokens += count(event.get("usage"), ["input_tokens", "output_tokens"]);
                }
                "turn.failed" | "error" => self.errors.push(kind.clone()),
                _ => {}
            },
            Some(Value::Array(_)) => {
                return Err(PyError::new("TypeError", "unhashable type: 'list'"));
            }
            Some(Value::Object(_)) => {
                return Err(PyError::new("TypeError", "unhashable type: 'dict'"));
            }
            _ => {}
        }
        Ok(())
    }
}

/// `_failure`: event types, a timeout, the exit code and whether stderr had text, joined by `; `.
fn failure(tally: &Tally, returncode: Option<i32>, stderr: bool, timed_out: bool) -> String {
    let mut reasons = tally.errors.clone();
    if timed_out {
        reasons.push("the session timed out".to_owned());
    } else if reasons.is_empty() {
        reasons.push(
            if tally.completed {
                "no final message"
            } else {
                "the session did not complete"
            }
            .to_owned(),
        );
    }
    if let Some(code) = returncode.filter(|code| *code != 0) {
        reasons.push(format!("exit {code}"));
    }
    if stderr {
        reasons.push("stderr present".to_owned());
    }
    reasons.join("; ")
}

/// `parse_codex`: `has_result` needs a `turn.completed`, an agent message with text and exit 0. `stderr` says
/// whether the session wrote any.
///
/// # Errors
/// What Python raises on an event whose `type` is no string (`TypeError`); a line only Python reads as JSON
/// (`NaN`, a lone surrogate, nesting past 128) is a `ValueError` here, as in [`crate`]'s session parsing.
pub fn parse_codex(
    stdout: &str,
    returncode: Option<i32>,
    stderr: bool,
    timed_out: bool,
) -> Result<Outcome, PyError> {
    let mut tally = Tally::default();
    for line in py::splitlines(stdout) {
        match parse(line) {
            Ok(Some(Value::Object(event))) => tally.add(&event)?,
            Ok(_) => {}
            Err(py::json::OnlyPython) => {
                return Err(PyError::value(
                    "the session output holds JSON this build does not read",
                ));
            }
        }
    }
    let has_result = tally.completed && tally.has_text && returncode == Some(0) && !timed_out;
    Ok(Outcome {
        has_result,
        tokens: tally.tokens,
        error: if has_result {
            String::new()
        } else {
            failure(&tally, returncode, stderr, timed_out)
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DONE: &str = concat!(
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"1"}}"#,
        "\n",
        r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5,"cached_input_tokens":99}}"#
    );

    #[test]
    fn a_completed_turn_with_text_and_exit_zero_is_a_result_with_its_tokens() {
        let done = parse_codex(DONE, Some(0), false, false).unwrap();
        assert_eq!(
            (done.has_result, done.tokens, done.error.as_str()),
            (true, 15, "")
        );
    }

    #[test]
    fn the_reasons_a_session_has_no_result() {
        let why = |text: &str, code, stderr, timed_out| {
            parse_codex(text, code, stderr, timed_out).unwrap().error
        };
        assert_eq!(
            why("", Some(1), false, false),
            "the session did not complete; exit 1"
        );
        assert_eq!(
            why(DONE, Some(3), true, false),
            "no final message; exit 3; stderr present"
        );
        assert_eq!(why(DONE, None, false, true), "the session timed out");
        assert_eq!(
            why(r#"{"type":"turn.completed"}"#, Some(0), false, false),
            "no final message"
        );
        assert_eq!(
            why(
                "{\"type\":\"error\"}\n{\"type\":\"turn.failed\"}",
                Some(1),
                false,
                false
            ),
            "error; turn.failed; exit 1"
        );
    }

    #[test]
    fn a_type_that_cannot_be_hashed_raises_as_python_does() {
        let error = parse_codex(r#"{"type":[]}"#, Some(0), false, false).unwrap_err();
        assert_eq!(error.text(), "TypeError: unhashable type: 'list'");
    }
}
