//! The pieces of an extract line that every transcript decoder shares: the length limits and how a text, a tool
//! call and a tool result become a line (`capture/event_lines.py`).

use super::Tools;
use super::value::{is_dict, text};
use crate::py::json::value::PyValue;
use crate::py::{squash, strip};

/// An owner's words are kept longer than a subagent report.
pub const HUMAN_LIMIT: usize = 2000;
pub const REPORT_LIMIT: usize = 800;
pub const AGENT_LIMIT: usize = 1500;
pub const ARG_LIMIT: usize = 200;
pub const ERROR_LIMIT: usize = 400;
const TOOL_ARGS: [&str; 3] = ["command", "file_path", "description"];

/// `flat`: the first `limit * 8` characters with their whitespace collapsed, cut to `limit` characters. A text that
/// is mostly whitespace can come out shorter than `limit` with its tail lost, as in Python.
#[must_use]
pub fn flat(text: &str, limit: usize) -> String {
    let head: String = text.chars().take(limit * 8).collect();
    let cut: String = squash(&head).chars().take(limit).collect();
    strip(&cut).to_owned()
}

/// `text_of`: a string, or the text blocks of a list joined by one space; `""` for anything else.
#[must_use]
pub fn text_of(content: Option<&PyValue>) -> String {
    let Some(PyValue::List(items)) = content else {
        return content
            .and_then(text)
            .map(std::borrow::Cow::into_owned)
            .unwrap_or_default();
    };
    let mut parts: Vec<String> = Vec::new();
    for block in items {
        if let Some(plain) = text(block) {
            parts.push(plain.into_owned());
        } else if is_dict(block) {
            let kind = block.get("type");
            let is_text = kind.is_none_or(|k| text(k).is_some_and(|t| t == "text"));
            if let (true, Some(body)) = (is_text, block.get("text").and_then(text)) {
                parts.push(body.into_owned());
            }
        }
    }
    parts.join(" ")
}

/// `name_of`: a non-empty string, else `?`.
#[must_use]
pub fn name_of(value: Option<&PyValue>) -> String {
    value
        .and_then(text)
        .filter(|t| !t.is_empty())
        .map_or_else(|| "?".to_owned(), std::borrow::Cow::into_owned)
}

/// `tool_arg`: the first of `command`, `file_path`, `description` that is a string (an empty one counts).
#[must_use]
pub fn tool_arg(input: Option<&PyValue>) -> String {
    let Some(dict @ PyValue::Dict(_)) = input else {
        return String::new();
    };
    TOOL_ARGS
        .iter()
        .find_map(|key| dict.get(key).and_then(text))
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

/// `tool_use_line`: `TOOL <name>: <argument>`; a string `id` remembers the name for the result.
pub fn tool_use_line(
    name: Option<&PyValue>,
    id: Option<&PyValue>,
    argument: &str,
    tools: &mut Tools,
) -> String {
    let name = name_of(name);
    if let Some(id) = id.and_then(text) {
        tools.names.insert(id.into_owned(), name.clone());
    }
    format!("TOOL {name}: {}", flat(argument, ARG_LIMIT))
}

/// `result_event`: the line a tool result gives, or `None`. A failure starts a run of failing; the first success
/// after it says `TOOL OK`; the answer to `AskUserQuestion` is the owner's.
pub fn result_event(
    is_error: bool,
    content: impl FnOnce() -> String,
    name: &str,
    tools: &mut Tools,
) -> Option<String> {
    if is_error {
        tools.failing.insert(name.to_owned(), true);
        return Some(format!(
            "TOOL ERROR {name}: {}",
            flat(&content(), ERROR_LIMIT)
        ));
    }
    let was_failing = tools.failing.get(name).copied().unwrap_or(false);
    tools.failing.insert(name.to_owned(), false);
    if name == "AskUserQuestion" {
        return Some(format!("OWNER ANSWER: {}", flat(&content(), REPORT_LIMIT)));
    }
    was_failing.then(|| format!("TOOL OK {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::py::json::value::parse_value;

    fn v(text: &str) -> PyValue {
        parse_value(text).expect("readable").expect("JSON")
    }

    #[test]
    fn flat_collapses_cuts_and_strips() {
        assert_eq!(flat("  a \n\t b  ", 10), "a b");
        assert_eq!(flat("abcdef", 3), "abc");
        assert_eq!(flat("ab  cd", 3), "ab");
        assert_eq!(flat("a\u{1c}b\u{2028}c", 10), "a b c");
    }

    #[test]
    fn text_of_joins_text_blocks_only() {
        let content = v(
            r#"["a", {"text": "b"}, {"type": "image", "text": "c"}, {"type": "text", "text": 1}, 5]"#,
        );
        assert_eq!(text_of(Some(&content)), "a b");
        assert_eq!(text_of(Some(&v("7"))), "");
    }

    #[test]
    fn tool_arg_takes_the_first_string_even_empty() {
        let input = v(r#"{"command": "", "file_path": "x"}"#);
        assert_eq!(tool_arg(Some(&input)), "");
        let input = v(r#"{"command": 3, "file_path": "x"}"#);
        assert_eq!(tool_arg(Some(&input)), "x");
    }

    #[test]
    fn a_failure_run_ends_with_one_ok_line() {
        let mut tools = Tools::default();
        assert!(
            result_event(true, || "boom".into(), "Bash", &mut tools)
                .unwrap()
                .starts_with("TOOL ERROR Bash: boom")
        );
        assert_eq!(
            result_event(false, String::new, "Bash", &mut tools).as_deref(),
            Some("TOOL OK Bash")
        );
        assert_eq!(result_event(false, String::new, "Bash", &mut tools), None);
    }
}
