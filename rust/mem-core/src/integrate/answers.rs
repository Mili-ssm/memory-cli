//! The lines of a model session's answer (`answers.py`): only rows, `none` and `#` comments are accepted.

use crate::notes::{Row, parse_rows};
use crate::py;

const FENCE: &str = "```";

/// `row_of`: the row when the line is exactly one well-formed row.
pub(super) fn row_of(line: &str) -> Option<Row> {
    let (mut rows, bad) = parse_rows(line);
    (rows.len() == 1 && bad.is_empty()).then(|| rows.remove(0))
}

fn is_valid(line: &str) -> bool {
    line == "none" || line.starts_with('#') || row_of(line).is_some()
}

/// `_FENCE_LINE`: three backticks and ASCII letters.
fn is_fence_line(text: &str) -> bool {
    text.strip_prefix(FENCE)
        .is_some_and(|tag| tag.bytes().all(|b| b.is_ascii_alphabetic()))
}

/// `_content_lines`: non-blank lines without fence lines; `None` when a line starts with a fence but is not one.
fn content_lines(answer: &str) -> Option<Vec<&str>> {
    let mut lines = Vec::new();
    for text in py::splitlines(answer)
        .into_iter()
        .map(py::strip)
        .filter(|text| !text.is_empty())
    {
        if !text.starts_with(FENCE) {
            lines.push(text);
        } else if !is_fence_line(text) {
            return None;
        }
    }
    Some(lines)
}

/// `answer_lines`: the answer's lines (fence and blank lines dropped), or `None` when it is empty or only comments,
/// any line is neither a row, `none` nor a `#` comment, a line starts with a fence but is not just a fence, or
/// `none` comes with a row.
#[must_use]
pub fn answer_lines(answer: &str) -> Option<Vec<String>> {
    let lines = content_lines(answer)?;
    if !lines.iter().all(|line| is_valid(line)) || lines.iter().all(|line| line.starts_with('#')) {
        return None;
    }
    if lines.contains(&"none")
        && lines
            .iter()
            .any(|line| *line != "none" && !line.starts_with('#'))
    {
        return None;
    }
    Some(lines.into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::answer_lines;

    const ROW: &str = "n | s:a#b | append | 0123456789";

    #[test]
    fn rows_none_and_comments_are_taken_and_fences_dropped() {
        let got = answer_lines(&format!("```text\n# why\n{ROW}\n\n```\n")).unwrap();
        assert_eq!(got, ["# why", ROW]);
        assert_eq!(answer_lines("none").unwrap(), ["none"]);
    }

    #[test]
    fn an_answer_that_decides_nothing_or_contradicts_itself_is_none() {
        for answer in [
            "",
            "# only a comment",
            "prose",
            &format!("none\n{ROW}"),
            "```text extra\nnone",
            "```json{\nnone",
        ] {
            assert_eq!(answer_lines(answer), None, "{answer:?}");
        }
        assert!(answer_lines(&format!("none\n# c\n{ROW}x")).is_none());
    }
}
