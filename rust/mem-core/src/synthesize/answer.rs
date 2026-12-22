//! The reference session's answer (`references.py` `parse_answer`): `<part> | <number> | <path or none>` lines.

use super::sections::{Number, is_digit};
use crate::py;

/// What the answer says (`references.Answer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// (part, number, target or `none`), in order of first appearance without repeats.
    pub found: Vec<(String, Number, String)>,
    pub unreadable: usize,
    /// Readable lines dropped as repeats: found + unreadable + repeated = the non-blank, non-fence lines.
    pub repeated: usize,
    /// The answer is exactly the word `nothing`: an explicit empty result.
    pub nothing: bool,
}

/// `re.fullmatch(r"\s*nothing\.?\s*", answer, re.IGNORECASE)`: `i` also matches the dotless `ı` and `İ`, as the
/// case folding of `re` does.
fn is_nothing(answer: &str) -> bool {
    let word = py::strip(answer);
    let word = word.strip_suffix('.').unwrap_or(word);
    let mut chars = word.chars();
    "nothing".chars().all(|expected| {
        chars.next().is_some_and(|c| {
            c.to_lowercase().eq(expected.to_lowercase())
                || (expected == 'i' && matches!(c, '\u{131}' | '\u{130}'))
        })
    }) && chars.next().is_none()
}

/// `FENCE_LINE.match(line)`: the line opens or closes a fenced block.
fn is_fence(line: &str) -> bool {
    let rest = line.trim_start_matches(py::is_space);
    rest.starts_with("```") || rest.starts_with("~~~")
}

fn skip(s: &str) -> &str {
    s.trim_start_matches(py::is_space)
}

/// `ANSWER_LINE.match(line)`: (part, number digits, target).
fn answer_line(line: &str) -> Option<(&str, &str, &str)> {
    let rest = skip(line);
    let rest = skip(rest.strip_prefix('`').unwrap_or(rest));
    let ends_part = |c: char| c == '|' || c == '`' || py::is_space(c);
    let end = rest.find(ends_part)?;
    let (part, rest) = rest.split_at(end);
    let rest = skip(skip(rest).strip_prefix('|')?);
    let end = rest.find(|c: char| !is_digit(c))?;
    let (digits, rest) = rest.split_at(end);
    let rest = skip(skip(rest).strip_prefix('|')?);
    let rest = rest.strip_prefix('`').unwrap_or(rest);
    let end = rest.find(ends_part).unwrap_or(rest.len());
    let (target, rest) = rest.split_at(end);
    let rest = rest.strip_prefix('`').unwrap_or(rest);
    (!part.is_empty() && !digits.is_empty() && !target.is_empty() && rest.chars().all(py::is_space))
        .then_some((part, digits, target))
}

/// `parse_answer`: blank lines and code fence lines are ignored; `None`/`NONE` mean `none`; backticks, angle
/// brackets and a trailing full stop around a target are stripped.
#[must_use]
pub fn parse_answer(answer: &str) -> Answer {
    if is_nothing(answer) {
        return Answer {
            found: Vec::new(),
            unreadable: 0,
            repeated: 0,
            nothing: true,
        };
    }
    let (mut found, mut unreadable, mut readable) = (Vec::new(), 0, 0);
    for line in py::splitlines(answer) {
        if py::strip(line).is_empty() || is_fence(line) {
            continue;
        }
        let Some((part, digits, target)) = answer_line(line) else {
            unreadable += 1;
            continue;
        };
        let trim = |s: &str| s.trim_matches(['`', '<', '>']).to_owned();
        let target = trim(target);
        let target = trim(target.strip_suffix('.').unwrap_or(&target));
        let target = if target.eq_ignore_ascii_case("none") {
            "none".to_owned()
        } else {
            target
        };
        let part = part.strip_prefix("s:").unwrap_or(part);
        readable += 1;
        let entry = (
            part.rsplit('#').next().unwrap_or("").to_owned(),
            Number::of(digits),
            target,
        );
        if !found.contains(&entry) {
            found.push(entry);
        }
    }
    Answer {
        repeated: readable - found.len(),
        found,
        unreadable,
        nothing: false,
    }
}
