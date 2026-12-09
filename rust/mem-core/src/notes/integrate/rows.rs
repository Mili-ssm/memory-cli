//! The rows file of `mem synthesis integrate` (`integrate/rows.py` `parse_rows`): one line says which note joins which
//! part of a synthesis, and how.

use crate::py;

/// What a row does to the part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Action {
    Append,
    /// `unit N`: the number as written (no leading zero, any length).
    Unit(String),
}

/// One well-formed row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub note: String,
    /// `s:HANDLE#SECTION`.
    pub target: String,
    pub action: Action,
    pub fingerprint: String,
}

/// `_NOTE`: no white space and no `|`.
fn is_note(text: &str) -> bool {
    !text.is_empty() && !text.contains(py::is_space) && !text.contains('|')
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `_TARGET`: `s:` and a handle, `#`, a section handle (characters `[a-z0-9-]`).
fn is_target(text: &str) -> bool {
    text.strip_prefix("s:")
        .and_then(|rest| rest.split_once('#'))
        .is_some_and(|(handle, section)| is_name(handle) && is_name(section))
}

/// `_ACTION`: `append`, or `unit` and a positive number without a leading zero.
fn action_of(text: &str) -> Option<Action> {
    if text == "append" {
        return Some(Action::Append);
    }
    let number = text.strip_prefix("unit ")?;
    let valid = number.bytes().all(|b| b.is_ascii_digit()) && !number.starts_with('0');
    (valid && !number.is_empty()).then(|| Action::Unit(number.to_owned()))
}

fn is_fingerprint(text: &str) -> bool {
    text.len() == 10
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `_parse_line`: the row of a line, `None` when it is malformed.
fn parse_line(line: &str) -> Option<Row> {
    let parts: Vec<&str> = line.split('|').map(py::strip).collect();
    let [note, target, action, fingerprint] = parts[..] else {
        return None;
    };
    let action = action_of(action)?;
    // it becomes a command argument; the target always starts with `s:`
    if note.starts_with('-') || !is_note(note) || !is_target(target) || !is_fingerprint(fingerprint)
    {
        return None;
    }
    Some(Row {
        note: note.to_owned(),
        target: target.to_owned(),
        action,
        fingerprint: fingerprint.to_owned(),
    })
}

/// `parse_rows`: the rows and the messages of the malformed lines; blank lines and `#` lines are ignored.
pub(super) fn parse_rows(raw: &str) -> (Vec<Row>, Vec<String>) {
    let mut rows = Vec::new();
    let mut bad = Vec::new();
    for (n, line) in py::splitlines(raw).into_iter().enumerate() {
        let text = py::strip(line);
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        match parse_line(text) {
            Some(row) => rows.push(row),
            None => bad.push(format!(
                "line {}: not `NOTE | s:HANDLE#SECTION | append | FINGERPRINT` or `... | unit N | ...`: {text}",
                n + 1
            )),
        }
    }
    (rows, bad)
}

#[cfg(test)]
mod tests {
    use super::{Action, parse_rows};

    const GOOD: &str = "note-a | s:syn#part | append | 0123456789";

    #[test]
    fn a_well_formed_row_is_read_and_blank_and_comment_lines_are_skipped() {
        let (rows, bad) = parse_rows(&format!(
            "# c\n\n  {GOOD}  \nn | s:a#b | unit 12 | abcdef0123\n"
        ));
        assert_eq!(bad, Vec::<String>::new());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].action, Action::Append);
        assert_eq!(rows[0].target, "s:syn#part");
        assert_eq!(rows[1].action, Action::Unit("12".to_owned()));
    }

    #[test]
    fn a_malformed_line_is_reported_with_its_number() {
        for line in [
            "a | s:x#y | append",
            "a | s:x#y | append | 0123456789 | x",
            "-a | s:x#y | append | 0123456789",
            "a b | s:x#y | append | 0123456789",
            "a | s:X#y | append | 0123456789",
            "a | s:x | append | 0123456789",
            "a | s:x#y | unit 0 | 0123456789",
            "a | s:x#y | unit 01 | 0123456789",
            "a | s:x#y | unit | 0123456789",
            "a | s:x#y | appendix | 0123456789",
            "a | s:x#y | append | 0123456789A",
            "a | s:x#y | append | 012345678",
        ] {
            let (rows, bad) = parse_rows(&format!("\n{line}\n"));
            assert!(rows.is_empty(), "{line}");
            assert_eq!(
                bad,
                [format!(
                    "line 2: not `NOTE | s:HANDLE#SECTION | append | FINGERPRINT` or `... | unit N | ...`: {line}"
                )],
                "{line}"
            );
        }
    }

    #[test]
    fn lines_are_cut_as_python_cuts_them() {
        let (rows, bad) = parse_rows(&format!("{GOOD}\u{2028}{GOOD}\r\n{GOOD}"));
        assert_eq!((rows.len(), bad.len()), (3, 0));
    }
}
