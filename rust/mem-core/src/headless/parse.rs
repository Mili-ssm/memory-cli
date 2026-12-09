//! The facts of one stream-json session (`headless.py` `parse` and its helpers): writes with their exit status,
//! denials, cost per model, the result.
//!
//! Python raises on a line whose JSON is not an object, on a tool part without `id` or `name`, and on the odd
//! shapes `_tool_uses` and `_result_text` do not guard; `parse` returns those as `ParseError::Raises` with
//! Python's exception class and text, in Python's order. The `claude` CLI never writes them.

mod line;
mod raise;

use crate::py;
use line::{Line, NONFINITE};
use raise::{Key, no_get, raises, type_name};
pub use raise::{ParseError, PythonError};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// `NO_COST`: the reason `cost_known` is false (the callers' stop-spending message).
pub const NO_COST: &str = "a session ended without a cost report";

/// What `parse` returns (Python's dict, same keys). `answer` is Python's `event.get("result") or ""`: any truthy
/// JSON value stays as it is, so a caller that prints or tests it does what Python does with that value.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub writes: u32,
    pub write_errors: u32,
    pub denied: u32,
    pub tool_errors: u32,
    pub model_usage: Value,
    pub cost: f64,
    pub cost_known: bool,
    pub error: bool,
    pub answer: Value,
    pub has_result: bool,
}

/// Tool call id -> (tool name, its `command` input), the values as JSON gave them.
type Uses = HashMap<Key, (Value, Value)>;

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_none_or(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn content(event: &Map<String, Value>) -> Option<&Vec<Value>> {
    event
        .get("message")?
        .as_object()?
        .get("content")?
        .as_array()
}

/// `part.get("type")` of a content part: Python's `.get` raises on anything but a dict.
fn part_object(part: &Value) -> Result<&Map<String, Value>, ParseError> {
    part.as_object().ok_or_else(|| no_get(part))
}

/// `_tool_uses`: the key `part["id"]`, the value `(part["name"], (part.get("input") or {}).get("command", ""))`,
/// then the dict's hash of the key, in that order.
fn tool_uses(parts: &[Value], uses: &mut Uses) -> Result<(), ParseError> {
    let mut found = Vec::new();
    for part in parts {
        let part = part_object(part)?;
        if part.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let id = part
            .get("id")
            .ok_or_else(|| raises("KeyError", "'id'".into()))?;
        let name = part
            .get("name")
            .ok_or_else(|| raises("KeyError", "'name'".into()))?;
        let command = match part.get("input") {
            Some(input) if truthy(Some(input)) => input
                .as_object()
                .ok_or_else(|| no_get(input))?
                .get("command")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
            _ => Value::String(String::new()),
        };
        found.push((Key::of(id)?, (name.clone(), command)));
    }
    uses.extend(found);
    Ok(())
}

/// `_result_text`: a string as it is; otherwise `" ".join(b.get("text", "") for b in body or [])`.
fn result_text(body: Option<&Value>) -> Result<String, ParseError> {
    let blocks = match body {
        Some(Value::String(text)) => return Ok(text.clone()),
        Some(Value::Array(blocks)) => blocks.iter().collect(),
        Some(Value::Object(map)) if !map.is_empty() => {
            // iterating a dict yields its keys, which are strings: `b.get` raises on the first
            return Err(no_get(&Value::String(String::new())));
        }
        Some(value) if truthy(Some(value)) && !value.is_object() => {
            return Err(raises(
                "TypeError",
                format!("'{}' object is not iterable", type_name(value)),
            ));
        }
        _ => Vec::new(),
    };
    let mut texts = Vec::with_capacity(blocks.len());
    for block in blocks {
        let block = block.as_object().ok_or_else(|| no_get(block))?;
        texts.push(
            block
                .get("text")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        );
    }
    let mut joined = Vec::with_capacity(texts.len());
    for (index, text) in texts.iter().enumerate() {
        let Value::String(text) = text else {
            return Err(raises(
                "TypeError",
                format!(
                    "sequence item {index}: expected str instance, {} found",
                    type_name(text)
                ),
            ));
        };
        joined.push(text.as_str());
    }
    Ok(joined.join(" "))
}

/// `WRITE_COMMAND.match`: `\s*mem synthesis (new|add|edit|append)\b` at the start of `command`.
fn is_write_command(command: &str) -> bool {
    let rest = command.trim_start_matches(py::is_space);
    let Some(rest) = rest.strip_prefix("mem synthesis ") else {
        return false;
    };
    ["new", "add", "edit", "append"].iter().any(|verb| {
        rest.strip_prefix(verb).is_some_and(|after| {
            !after
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

/// `_is_write`: `name == "Write" or (name == "Bash" and WRITE_COMMAND.match(command))`; `re.match` raises on a
/// `command` that is not a string.
fn is_write(name: &Value, command: &Value) -> Result<bool, ParseError> {
    match (name.as_str(), command) {
        (Some("Write"), _) => Ok(true),
        (Some("Bash"), Value::String(command)) => Ok(is_write_command(command)),
        (Some("Bash"), other) => Err(raises(
            "TypeError",
            format!(
                "expected string or bytes-like object, got '{}'",
                type_name(other)
            ),
        )),
        _ => Ok(false),
    }
}

/// `DENIED.search(text)`, case-insensitive as Python's `re.IGNORECASE` folds (`ſ` is `s`, `ı` is `i`, K is `k`).
fn denied(text: &str) -> bool {
    let folded: Vec<char> = text
        .chars()
        .map(|c| match c {
            'ı' => 'i',
            'ſ' => 's',
            other => other.to_lowercase().next().unwrap_or(other),
        })
        .collect();
    let at = |start: usize, word: &str| {
        let end = start + word.chars().count();
        folded
            .get(start..end)
            .is_some_and(|slice| slice.iter().copied().eq(word.chars()))
    };
    let near = |first: &str, second: &str, start: usize| {
        let after = start + first.chars().count();
        (0..=40)
            .take_while(|gap| *gap == 0 || folded.get(after + gap - 1).is_some_and(|c| *c != '\n'))
            .any(|gap| at(after + gap, second))
    };
    (0..folded.len()).any(|i| {
        at(i, "requested permissions")
            || at(i, "haven't granted")
            || (at(i, "permission") && near("permission", "denied", i))
            || (at(i, "denied") && near("denied", "permission", i))
    })
}

fn tally_result(
    out: &mut Parsed,
    uses: &Uses,
    part: &Map<String, Value>,
) -> Result<(), ParseError> {
    let key = match part.get("tool_use_id") {
        Some(id) => Key::of(id)?,
        None => Key::Str(String::new()),
    };
    let empty = || Value::String(String::new());
    let (name, command) = uses
        .get(&key)
        .cloned()
        .unwrap_or_else(|| (empty(), empty()));
    let text = result_text(part.get("content"))?;
    let failed = truthy(part.get("is_error"));
    if failed {
        out.tool_errors += 1;
        out.denied += u32::from(denied(&text));
    }
    if is_write(&name, &command)? {
        out.writes += 1;
        out.write_errors += u32::from(failed);
    }
    Ok(())
}

/// `float(value)` of a cost, `nan` where Python raises `TypeError`, `ValueError` or `OverflowError` (or reads a
/// `bool`); `NONFINITE` is the line reader's stand-in for `NaN`, `Infinity` or a number beyond `f64`.
fn cost_of(value: Option<&Value>) -> Result<f64, ParseError> {
    Ok(match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) if text == NONFINITE => f64::NAN,
        Some(Value::String(text)) if !py::strip(text).is_ascii() => {
            return Err(ParseError::OnlyPython); // `float` reads other scripts' digits
        }
        Some(Value::String(text)) => py::float(text).unwrap_or(f64::NAN),
        _ => f64::NAN,
    })
}

fn tally_final(out: &mut Parsed, event: &Map<String, Value>) -> Result<(), ParseError> {
    out.has_result = true;
    out.answer = match event.get("result") {
        Some(value) if truthy(Some(value)) => value.clone(),
        _ => Value::String(String::new()),
    };
    out.model_usage = match event.get("modelUsage") {
        Some(usage) if truthy(Some(usage)) => usage.clone(),
        _ => Value::Object(Map::new()),
    };
    let cost = cost_of(event.get("total_cost_usd"))?;
    out.cost_known = cost.is_finite() && cost >= 0.0;
    out.cost = if out.cost_known { cost } else { 0.0 };
    out.error = truthy(event.get("is_error"));
    Ok(())
}

/// A line with non-finite numbers is accepted only as a result whose cost is the one of them.
fn only_a_cost(event: &Value, nonfinite: usize) -> bool {
    nonfinite == 0
        || (nonfinite == 1
            && event.get("type").and_then(Value::as_str) == Some("result")
            && event.get("total_cost_usd").and_then(Value::as_str) == Some(NONFINITE))
}

fn tally_event(
    out: &mut Parsed,
    uses: &mut Uses,
    event: &Map<String, Value>,
) -> Result<(), ParseError> {
    let parts = content(event);
    match (event.get("type").and_then(Value::as_str), parts) {
        (Some("assistant"), Some(parts)) => tool_uses(parts, uses)?,
        (Some("user"), Some(parts)) => {
            for part in parts {
                let part = part_object(part)?;
                if part.get("type").and_then(Value::as_str) == Some("tool_result") {
                    tally_result(out, uses, part)?;
                }
            }
        }
        (Some("result"), _) => tally_final(out, event)?,
        _ => {}
    }
    Ok(())
}

/// `parse`: the facts of the stream-json `stdout`; a line that is not JSON is skipped.
///
/// # Errors
/// `ParseError::Raises` where Python's `parse` raises (the first such line, as Python reaches it), and
/// `ParseError::OnlyPython` for a line Python reads and this port cannot represent.
pub fn parse(stdout: &str) -> Result<Parsed, ParseError> {
    let mut out = Parsed {
        writes: 0,
        write_errors: 0,
        denied: 0,
        tool_errors: 0,
        model_usage: Value::Object(Map::new()),
        cost: 0.0,
        cost_known: false,
        error: true,
        answer: Value::String(String::new()),
        has_result: false,
    };
    let mut uses = Uses::new();
    for text in py::splitlines(stdout) {
        let (event, nonfinite) = match line::read(text) {
            Line::Skip => continue,
            Line::OnlyPython => return Err(ParseError::OnlyPython),
            Line::Event(event, nonfinite) => (event, nonfinite),
        };
        if !only_a_cost(&event, nonfinite) {
            return Err(ParseError::OnlyPython);
        }
        let Some(event) = event.as_object() else {
            return Err(no_get(&event));
        };
        tally_event(&mut out, &mut uses, event)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts(stdout: &str) -> Parsed {
        parse(stdout).expect("parsed")
    }

    fn raised(stdout: &str) -> String {
        parse(stdout).expect_err("raises").to_string()
    }

    fn line(value: &Value) -> String {
        format!("{value}\n")
    }

    fn assistant(id: &str, name: &str, command: &str) -> String {
        line(&json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": name, "input": {"command": command}}]}}))
    }

    fn user(id: &str, error: bool, text: &str) -> String {
        line(&json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": error, "content": text}]}}))
    }

    #[test]
    fn no_result_event_is_an_error_without_cost() {
        let parsed = facts("not json\n\n  \n{\"type\": \"system\"}\n");
        assert!(!parsed.has_result);
        assert!(parsed.error);
        assert!(!parsed.cost_known);
    }

    #[test]
    fn a_result_carries_answer_cost_and_usage() {
        let stdout = line(
            &json!({"type": "result", "result": "done", "total_cost_usd": 0.25,
            "modelUsage": {"m": {"costUSD": 0.25}}, "is_error": false}),
        );
        let parsed = facts(&stdout);
        assert!(parsed.has_result && !parsed.error && parsed.cost_known);
        assert_eq!((parsed.answer, parsed.cost), (json!("done"), 0.25));
        assert_eq!(parsed.model_usage, json!({"m": {"costUSD": 0.25}}));
    }

    #[test]
    fn a_bad_cost_is_unknown_and_zero() {
        for cost in [json!(null), json!(-1), json!(true), json!("x"), json!([1])] {
            let parsed = facts(&line(&json!({"type": "result", "total_cost_usd": cost})));
            assert!(!parsed.cost_known && parsed.cost == 0.0, "{cost}");
        }
        let parsed = facts(&line(
            &json!({"type": "result", "total_cost_usd": " 1_5.5 "}),
        ));
        assert_eq!((parsed.cost_known, parsed.cost), (true, 15.5));
    }

    #[test]
    fn writes_errors_and_denials_are_tallied() {
        let stdout = [
            assistant("a", "Write", ""),
            assistant("b", "Bash", " mem synthesis edit foo"),
            assistant("c", "Bash", "mem synthesis newer"),
            assistant("d", "Bash", "ls"),
            user("a", false, "ok"),
            user(
                "b",
                true,
                "The tool requested Permissions you haven't granted",
            ),
            user("c", false, "x"),
            user("d", true, "Permission to use it was DENIED"),
            user("zz", true, "orphan"),
        ]
        .concat();
        let parsed = facts(&stdout);
        assert_eq!(
            (
                parsed.writes,
                parsed.write_errors,
                parsed.tool_errors,
                parsed.denied
            ),
            (2, 1, 3, 2)
        );
    }

    #[test]
    fn the_denial_pattern_follows_the_regex() {
        for yes in [
            "denied: no permission",
            "permission was denied",
            "HAVEN'T GRANTED",
            "ReQuested Permissions",
        ] {
            assert!(denied(yes), "{yes}");
        }
        let far = format!("permission{}denied", "x".repeat(41));
        for no in ["permission\ndenied", "requested permission", far.as_str()] {
            assert!(!denied(no), "{no}");
        }
        assert!(denied(&format!("permission{}denied", "x".repeat(40))));
    }

    #[test]
    fn block_results_join_their_text_with_spaces() {
        let stdout = [
            assistant("a", "Write", ""),
            line(&json!({"type": "user", "message": {"content": [{"type": "tool_result",
                "tool_use_id": "a", "is_error": 1, "content": [{"text": "permission"}, {"text": "denied"}]}]}})),
        ]
        .concat();
        assert_eq!(facts(&stdout).denied, 1);
    }

    #[test]
    fn a_line_split_by_python_boundaries_is_not_json() {
        let stdout =
            line(&json!({"type": "result", "result": "a\u{2028}b"})).replace("\\u2028", "\u{2028}");
        assert!(!facts(&stdout).has_result);
    }

    fn assistant_part(part: &Value) -> String {
        line(&json!({"type": "assistant", "message": {"content": [part]}}))
    }

    fn user_part(part: &Value) -> String {
        line(&json!({"type": "user", "message": {"content": [part]}}))
    }

    #[test]
    fn python_raises_on_a_line_that_is_not_an_object() {
        for (text, class) in [
            ("[1]", "list"),
            ("7", "int"),
            ("1.5", "float"),
            ("\"s\"", "str"),
            ("null", "NoneType"),
            ("true", "bool"),
        ] {
            assert_eq!(
                raised(&format!("{text}\n")),
                format!("AttributeError: '{class}' object has no attribute 'get'")
            );
        }
        // not-JSON lines before it are skipped; the first raising line wins
        assert_eq!(
            raised("nope\n[]\n\"s\"\n"),
            "AttributeError: 'list' object has no attribute 'get'"
        );
    }

    #[test]
    fn python_raises_on_a_tool_part_it_cannot_read() {
        let part = |extra: Value| {
            let mut base = json!({"type": "tool_use", "id": "a", "name": "Bash"});
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assistant_part(&base)
        };
        let without = |key: &str| {
            let mut base = json!({"type": "tool_use", "id": "a", "name": "Bash"});
            base.as_object_mut().unwrap().remove(key);
            assistant_part(&base)
        };
        assert_eq!(raised(&without("id")), "KeyError: 'id'");
        assert_eq!(raised(&without("name")), "KeyError: 'name'");
        assert_eq!(
            raised(&assistant_part(&json!({"type": "tool_use"}))),
            "KeyError: 'id'"
        );
        assert_eq!(
            raised(&assistant_part(&json!(["x"]))),
            "AttributeError: 'list' object has no attribute 'get'"
        );
        for (input, class) in [
            (json!("ls"), "str"),
            (json!([1]), "list"),
            (json!(3), "int"),
            (json!(true), "bool"),
        ] {
            assert_eq!(
                raised(&part(json!({"input": input}))),
                format!("AttributeError: '{class}' object has no attribute 'get'")
            );
        }
        for falsy in [
            json!(null),
            json!(0),
            json!(""),
            json!([]),
            json!({}),
            json!(false),
        ] {
            assert!(parse(&part(json!({"input": falsy}))).is_ok(), "{falsy}");
        }
        assert_eq!(
            raised(&part(json!({"id": [1]}))),
            "TypeError: cannot use 'list' as a dict key (unhashable type: 'list')"
        );
        assert_eq!(
            raised(&part(json!({"id": {"a": 1}}))),
            "TypeError: cannot use 'dict' as a dict key (unhashable type: 'dict')"
        );
        // a non-tool part still needs `.get`; the order of the checks is Python's: id before name before input
        assert_eq!(
            raised(&assistant_part(&json!({"type": "tool_use", "input": 5}))),
            "KeyError: 'id'"
        );
        assert_eq!(
            raised(&assistant_part(
                &json!({"type": "tool_use", "id": "a", "input": 5})
            )),
            "KeyError: 'name'"
        );
    }

    #[test]
    fn python_raises_on_the_shapes_of_a_tool_result() {
        let bash = assistant("a", "Bash", "ls");
        let result = |body: Value| {
            [
                bash.clone(),
                user_part(&json!({"type": "tool_result", "tool_use_id": "a", "content": body})),
            ]
            .concat()
        };
        assert_eq!(
            raised(&user_part(&json!(1))),
            "AttributeError: 'int' object has no attribute 'get'"
        );
        assert_eq!(
            raised(&user_part(
                &json!({"type": "tool_result", "tool_use_id": [1]})
            )),
            "TypeError: cannot use 'list' as a dict key (unhashable type: 'list')"
        );
        assert_eq!(
            raised(&result(json!(5))),
            "TypeError: 'int' object is not iterable"
        );
        assert_eq!(
            raised(&result(json!(true))),
            "TypeError: 'bool' object is not iterable"
        );
        assert_eq!(
            raised(&result(json!(1.5))),
            "TypeError: 'float' object is not iterable"
        );
        assert_eq!(
            raised(&result(json!({"a": 1}))),
            "AttributeError: 'str' object has no attribute 'get'"
        );
        assert_eq!(
            raised(&result(json!(["x"]))),
            "AttributeError: 'str' object has no attribute 'get'"
        );
        assert_eq!(
            raised(&result(json!([{"text": "a"}, {"text": 5}]))),
            "TypeError: sequence item 1: expected str instance, int found"
        );
        assert_eq!(
            raised(&result(json!([{"text": null}]))),
            "TypeError: sequence item 0: expected str instance, NoneType found"
        );
        // every element is read before the join checks the types
        assert_eq!(
            raised(&result(json!([{"text": 5}, 3]))),
            "AttributeError: 'int' object has no attribute 'get'"
        );
        for fine in [
            json!(null),
            json!(0),
            json!(false),
            json!([]),
            json!({}),
            json!([{}]),
            json!("t"),
        ] {
            assert!(parse(&result(fine.clone())).is_ok(), "{fine}");
        }
    }

    #[test]
    fn python_raises_when_a_write_check_gets_a_command_that_is_not_text() {
        let stdout = |name: &str, command: Value| {
            [
                line(&json!({"type": "assistant", "message": {"content": [
                    {"type": "tool_use", "id": "a", "name": name, "input": {"command": command}}]}})),
                user("a", false, "ok"),
            ]
            .concat()
        };
        assert_eq!(
            raised(&stdout("Bash", json!(5))),
            "TypeError: expected string or bytes-like object, got 'int'"
        );
        assert_eq!(
            raised(&stdout("Bash", json!(null))),
            "TypeError: expected string or bytes-like object, got 'NoneType'"
        );
        assert_eq!(facts(&stdout("Write", json!(5))).writes, 1);
        assert_eq!(facts(&stdout("Read", json!(5))).writes, 0);
    }

    #[test]
    fn ids_match_as_python_dict_keys() {
        let stdout = [
            line(&json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": 1, "name": "Write"},
                {"type": "tool_use", "id": null, "name": "Write"}]}})),
            line(&json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": 1.0},
                {"type": "tool_result", "tool_use_id": true},
                {"type": "tool_result", "tool_use_id": null},
                {"type": "tool_result"},
                {"type": "tool_result", "tool_use_id": 2}]}})),
        ]
        .concat();
        assert_eq!(facts(&stdout).writes, 3);
    }

    #[test]
    fn a_truthy_result_that_is_not_text_stays_as_it_is() {
        for result in [
            json!(5),
            json!({"a": 1}),
            json!([1]),
            json!(true),
            json!(-0.5),
        ] {
            let parsed = facts(&line(&json!({"type": "result", "result": result})));
            assert_eq!(parsed.answer, result);
        }
        for falsy in [
            json!(null),
            json!(0),
            json!(false),
            json!([]),
            json!({}),
            json!(""),
        ] {
            let parsed = facts(&line(&json!({"type": "result", "result": falsy})));
            assert_eq!(parsed.answer, json!(""), "{falsy}");
        }
        assert_eq!(facts(&line(&json!({"type": "result"}))).answer, json!(""));
    }

    #[test]
    fn a_cost_python_reads_as_not_finite_is_unknown_without_losing_the_line() {
        for cost in [
            "NaN",
            "Infinity",
            "-Infinity",
            "1e400",
            "-1e400",
            "1e999999",
        ] {
            let parsed = facts(&format!(
                "{{\"type\": \"result\", \"result\": \"x\", \"total_cost_usd\": {cost}, \"is_error\": false}}\n"
            ));
            assert!(
                parsed.has_result && !parsed.cost_known && parsed.cost == 0.0,
                "{cost}"
            );
            assert_eq!(parsed.answer, json!("x"));
        }
        let big = format!(
            "{{\"type\": \"result\", \"total_cost_usd\": {}}}\n",
            "9".repeat(400)
        );
        assert!(!facts(&big).cost_known);
        for text in ["inf", "nan", "-Infinity", "1e400", "١٢"] {
            let outcome = parse(&line(&json!({"type": "result", "total_cost_usd": text})));
            if text == "١٢" {
                assert_eq!(outcome, Err(ParseError::OnlyPython));
            } else {
                assert!(!outcome.unwrap().cost_known, "{text}");
            }
        }
        assert!(facts(&line(&json!({"type": "result", "total_cost_usd": "1e300"}))).cost_known);
    }

    #[test]
    fn a_non_finite_number_elsewhere_is_only_python() {
        for text in [
            "{\"type\": \"result\", \"total_cost_usd\": 1, \"result\": NaN}\n",
            "{\"type\": \"assistant\", \"x\": 1e400}\n",
            "NaN\n",
            "{\"type\": \"result\", \"total_cost_usd\": NaN, \"modelUsage\": {\"m\": Infinity}}\n",
            "\"\\ud800\"\n",
        ] {
            assert_eq!(parse(text), Err(ParseError::OnlyPython), "{text}");
        }
        // a line Python skips stays skipped, with or without the words in a string
        assert!(!facts("{\"x\": \"NaN\" nope\n").has_result);
    }
}
