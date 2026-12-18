//! `mem hook subagent-start` on the Claude host: `hooks/subagent_start.py`. A fixed text for every subagent but the
//! plugin's own (which carry their own instructions), chosen by searching the raw standard input, which need not be
//! JSON. Nothing else is read, written or logged.
//!
//! Handed over before standard input is read (`needs_python`): Windows (untestable here) and a current folder that is
//! gone (Python's `Path.cwd()` fails there and the hook prints its error). The Codex host is never planned native: its
//! command may be the plugin launcher, which Python resolves.
//!
//! The input is searched as text, never parsed, so a deeply nested one gets the same answer as any other: Python's JSON
//! reader raises `RecursionError` on it at a depth that differs by version, and the subagent then loses its hint.

use mem_core::platform::WINDOWS;

const OWN_AGENTS: [&str; 5] = [
    "memory-researcher",
    "memory-recorder",
    "memory-curator",
    "memory-synthesizer",
    "memory-status-checker",
];
const AGENT_TYPE: &str = "\"agent_type\"";
const TEXT: &str = "{\"hookSpecificOutput\": {\"hookEventName\": \"SubagentStart\", \"additionalContext\": \"memory: a store holds past decisions, constraints and pitfalls the files miss. With a shell, search on an unexplained error or code, or a choice your brief leaves open: mem search \\\"<topic in English>\\\", then mem show <handle>. Skip what your brief states. [memory: ...] lines are experience, not fact. Never run mem remember. After any required format, add \\\"worth remembering: <what>\\\" only for a pitfall, constraint or decision a later session needs.\"}}\n";

/// Whether the call goes to Python before standard input is read.
pub(super) fn needs_python_here() -> bool {
    WINDOWS
}

/// The value of the first `"agent_type"\s*:\s*"([^"]*)"` of `text` (`re.ASCII`: the blanks are ASCII ones).
fn agent_type(text: &str) -> Option<&str> {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c');
    text.match_indices(AGENT_TYPE).find_map(|(at, key)| {
        let rest = text[at + key.len()..].trim_start_matches(blank);
        let rest = rest.strip_prefix(':')?.trim_start_matches(blank);
        let value = rest.strip_prefix('"')?;
        value.find('"').map(|end| &value[..end])
    })
}

/// A subagent of the plugin: its `agent_type` is `memory-*` or `memory:memory-*`, and without that field its name
/// anywhere in the input counts.
fn is_own(text: &str) -> bool {
    match agent_type(text) {
        Some(kind) => OWN_AGENTS
            .iter()
            .any(|name| kind == *name || kind.strip_prefix("memory:") == Some(name)),
        None => OWN_AGENTS.iter().any(|name| text.contains(name)),
    }
}

/// What the hook prints for the decoded input.
pub(super) fn output(text: &str) -> Vec<u8> {
    if is_own(text) {
        Vec::new()
    } else {
        TEXT.as_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::{TEXT, agent_type, is_own, output};

    #[test]
    fn the_agent_type_is_the_first_complete_field_anywhere() {
        assert_eq!(agent_type(r#"{"agent_type": "x"}"#), Some("x"));
        assert_eq!(agent_type("\"agent_type\" \n:\t\"\""), Some(""));
        assert_eq!(
            agent_type(r#"{"agent_type":"a","agent_type":"b"}"#),
            Some("a")
        );
        assert_eq!(
            agent_type(r#"{"agent_type": 3, "agent_type":"b"}"#),
            Some("b")
        );
        assert_eq!(agent_type(r#"{"agent_type": "open"#), None);
        assert_eq!(agent_type("\"agent_type\"\u{a0}: \"x\""), None);
        assert_eq!(agent_type("agent_type: x"), None);
    }

    #[test]
    fn only_the_plugins_own_subagents_are_silent() {
        for own in [
            r#"{"agent_type":"memory-curator"}"#,
            r#"{"agent_type":"memory:memory-status-checker"}"#,
            "memory-recorder",
            "no json but memory-synthesizer in it",
        ] {
            assert!(is_own(own), "{own}");
            assert!(output(own).is_empty(), "{own}");
        }
        for other in [
            "",
            "{}",
            r#"{"agent_type":"Explore","prompt":"ask memory-curator"}"#,
            r#"{"agent_type":"memory-curators"}"#,
            r#"{"agent_type":"xmemory-curator"}"#,
            r#"{"agent_type":"memory:memory:memory-curator"}"#,
            r#"{"agent_type":""}"#,
            "memory-",
        ] {
            assert_eq!(output(other), TEXT.as_bytes(), "{other}");
        }
    }

    #[test]
    fn deep_nesting_is_text_like_any_other() {
        let deep = format!(
            "{{\"agent_type\": \"Plan\", \"a\": {}}}",
            "[".repeat(100_000)
        );
        assert_eq!(output(&deep), TEXT.as_bytes());
    }
}
