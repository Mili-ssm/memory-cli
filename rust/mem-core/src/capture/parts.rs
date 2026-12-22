//! What is read back from an extract text: its pieces, its line kinds and its line bodies (`parts`, `counts`,
//! `_bodies`, `outcome` of `capture/extract.py`).

use super::digits::is_digit;
use crate::py::chars::is_word;
use crate::py::{is_space, squash};

pub const PART_SIZE: usize = 40_000;
const LINE_KINDS: [&str; 7] = [
    "OWNER",
    "OWNER ANSWER",
    "REPORT",
    "AGENT",
    "TOOL",
    "TOOL ERROR",
    "TOOL OK",
];
/// The alternatives of `_KIND_RE`, in its order.
const KIND_ORDER: [&str; 7] = [
    "OWNER ANSWER",
    "OWNER",
    "REPORT",
    "AGENT",
    "TOOL ERROR",
    "TOOL OK",
    "TOOL",
];
const FAILED: [&str; 6] = [
    "owner_correction",
    "failed_then_passed",
    "verified_review_finding",
    "delegation_failed",
    "rework",
    "repeated_tool_error",
];
const WORKED: [&str; 3] = [
    "owner_approval",
    "owner_request_paid_off",
    "effective_practice",
];

/// The case outcome a capture signal records; an unknown signal is `seen`.
#[must_use]
pub fn outcome(signal: &str) -> &'static str {
    if FAILED.contains(&signal) {
        "failed"
    } else if WORKED.contains(&signal) {
        "worked"
    } else {
        "seen"
    }
}

/// Split at line boundaries into pieces of at most `size` characters (a longer line is a piece of its own).
#[must_use]
pub fn parts(text: &str, size: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut length = 0;
    for line in text.split('\n') {
        let width = line.chars().count();
        if !current.is_empty() && length + 1 + width > size {
            pieces.push(current.join("\n"));
            current.clear();
            length = 0;
        }
        length += width + usize::from(!current.is_empty());
        current.push(line);
    }
    pieces.push(current.join("\n"));
    pieces
}

/// The text after the `[<digits>] ` that starts every extract line (`\[\d+\] `).
fn after_number(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('[')?;
    let digits = rest.find(|c: char| !is_digit(c)).unwrap_or(rest.len());
    rest[digits..].strip_prefix("] ").filter(|_| digits > 0)
}

/// The kind of an extract line: `_KIND_RE`, whose label must end at a word boundary.
fn kind_of(line: &str) -> Option<&'static str> {
    let rest = after_number(line)?;
    KIND_ORDER.iter().copied().find(|label| {
        rest.strip_prefix(label)
            .is_some_and(|after| !after.chars().next().is_some_and(is_word))
    })
}

/// How many lines of each kind an extract holds, in the order of the kinds.
#[must_use]
pub fn counts(extract_text: &str) -> Vec<(&'static str, usize)> {
    let mut result: Vec<(&'static str, usize)> = LINE_KINDS.iter().map(|k| (*k, 0)).collect();
    for line in extract_text.split('\n') {
        if let Some(kind) = kind_of(line)
            && let Some(slot) = result.iter_mut().find(|(k, _)| *k == kind)
        {
            slot.1 += 1;
        }
    }
    result
}

/// `TOOL <name>: ` or `TOOL ERROR <name>: `: the `\S+` is the longest run of non-space that ends in a colon
/// followed by one space.
fn tool_key<'a>(rest: &'a str, label: &str) -> Option<(String, &'a str)> {
    let after = rest.strip_prefix(label)?.strip_prefix(' ')?;
    let run_end = after.find(is_space).unwrap_or(after.len());
    let run = &after[..run_end];
    let name = run.strip_suffix(':').filter(|n| !n.is_empty())?;
    let body = after[run_end..].strip_prefix(' ')?;
    Some((format!("{label} {name}"), body))
}

/// One line of an extract as `(label, body)`: `_BODY_RE`, with the body's whitespace collapsed.
fn body_of(line: &str) -> Option<(String, String)> {
    let rest = after_number(line)?;
    for label in ["OWNER ANSWER", "OWNER", "REPORT", "AGENT"] {
        if let Some(body) = rest
            .strip_prefix(label)
            .and_then(|after| after.strip_prefix(": "))
        {
            return Some((label.to_owned(), squash(body)));
        }
    }
    ["TOOL ERROR", "TOOL"]
        .iter()
        .find_map(|label| tool_key(rest, label))
        .map(|(key, body)| (key, squash(body)))
}

/// The `(label, body)` of every line of an extract that has one.
#[must_use]
pub fn bodies(extract_text: &str) -> Vec<(String, String)> {
    extract_text.split('\n').filter_map(body_of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_split_at_line_boundaries() {
        assert_eq!(parts("aa\nbb\ncc", 5), ["aa\nbb", "cc"]);
        assert_eq!(parts("", 5), [""]);
        assert_eq!(parts("abcdefgh\nx", 3), ["abcdefgh", "x"]);
    }

    #[test]
    fn counts_need_a_word_boundary_after_the_label() {
        let c = counts(
            "[1] OWNER: a\n[2] OWNER ANSWER: b\n[3] OWNERS: x\n[4] TOOL ERRORS x\n[x] AGENT: y",
        );
        let get = |k: &str| c.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        assert_eq!(get("OWNER"), Some(1));
        assert_eq!(get("OWNER ANSWER"), Some(1));
        assert_eq!(get("TOOL"), Some(1));
        assert_eq!(get("AGENT"), Some(0));
    }

    #[test]
    fn bodies_key_a_tool_line_by_its_name() {
        let got = bodies(
            "[1] TOOL ERROR Bash: boom  x\n[2] TOOL Read: y\n[3] TOOL Bash:: z\n[4] TOOL : w\n[5] OWNER: o",
        );
        assert_eq!(
            got,
            [
                ("TOOL ERROR Bash", "boom x"),
                ("TOOL Read", "y"),
                ("TOOL Bash:", "z"),
                ("OWNER", "o"),
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
    }

    #[test]
    fn outcome_maps_signals() {
        assert_eq!(outcome("rework"), "failed");
        assert_eq!(outcome("owner_approval"), "worked");
        assert_eq!(outcome("decision_with_reason"), "seen");
    }
}
