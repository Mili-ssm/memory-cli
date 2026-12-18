//! The parts of a synthesis text (`syntheses/document.py` `load_one`, `_sections_of`) and the checks on a fixer's
//! change to them (`pipeline.py` `section_handle`, `resolve_parts`, `split_parts`, `changed_outside`). As in Python,
//! the guard looks only at the parts: text before the first `## ` line is not guarded.

use crate::frontmatter;
pub use crate::notes::synthesis::Unjudged;
use crate::notes::synthesis::{
    broken_reason, frontmatter_refused, handle_of, headings, is_relative, links, sources_line,
    unquoted_file,
};
use crate::py;
use std::collections::{BTreeMap, BTreeSet};

/// The summary's handle: it is no part.
const SUMMARY: &str = "summary";

/// One section of a synthesis (`document.Section`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub handle: String,
    /// The heading as written.
    pub heading: String,
    /// The text under the heading, without surrounding blank lines.
    pub text: String,
    /// The link targets (file part) of its `Sources:` line; empty when it has none.
    pub sources: Vec<String>,
}

/// `document.section_handle` (the engine's copy in `pipeline.section_handle`): the handle `mem` gives a part.
#[must_use]
pub fn section_handle(heading: &str) -> String {
    handle_of(heading)
}

/// `_sections_of`: every section of a text, after its frontmatter.
fn sections_of(text: &str) -> Vec<Part> {
    let lines: Vec<&str> = text.split('\n').collect();
    let first =
        frontmatter::split(text).map_or(0, |parts| text[..parts.end()].matches('\n').count());
    let found = headings(&lines, first);
    found
        .iter()
        .enumerate()
        .map(|(n, &(at, heading))| {
            let end = found.get(n + 1).map_or(lines.len(), |&(next, _)| next);
            let body = lines[at + 1..end].join("\n").trim_matches('\n').to_owned();
            Part {
                handle: handle_of(heading),
                heading: heading.to_owned(),
                sources: sources_of(&body),
                text: body,
            }
        })
        .collect()
}

/// The file parts of the relative links of the `Sources:` line that closes `body`.
fn sources_of(body: &str) -> Vec<String> {
    let Some(line) = sources_line(body) else {
        return Vec::new();
    };
    links(line)
        .into_iter()
        .filter(|(_, target)| is_relative(target))
        .map(|(_, target)| unquoted_file(target))
        .collect()
}

/// `document.load_one(path).error`: why a synthesis text does not load, if it does not.
///
/// # Errors
/// [`Unjudged`] for a text whose error this port cannot word: YAML it refuses in words of its own (an undefined
/// alias, an impossible date, a Python tag) or builds a value from that it cannot (`!!binary`). Only the wording is
/// lost for the first kind (see [`parts_of`]); the driver words such a refusal itself.
pub fn load_error(text: &str) -> Result<Option<String>, Unjudged> {
    broken_reason(text)
}

/// `document.load_one(path).parts`: the sections of a synthesis text except the summary. A text that does not load
/// has none (the first section missing leaves the sections it has).
///
/// # Errors
/// [`Unjudged`] only for frontmatter with a tag PyYAML builds a value from (`!!binary`, `!!set`, `!!omap`, `!!pairs`)
/// and this loader does not: whether the text then loads depends on what PyYAML makes of it. The driver refuses the
/// synthesis as unreadable and writes nothing. Any other frontmatter this port cannot word is certainly refused by
/// PyYAML too, so the text has no parts.
pub fn parts_of(text: &str) -> Result<Vec<Part>, Unjudged> {
    let all = match load_error(text) {
        Ok(None) => sections_of(text),
        Ok(Some(reason)) if reason.ends_with("the first section must be `## Summary`") => {
            sections_of(text)
        }
        Ok(Some(_)) => Vec::new(),
        Err(_) if frontmatter_refused(text) => Vec::new(),
        Err(unjudged) => return Err(unjudged),
    };
    Ok(all.into_iter().filter(|s| s.handle != SUMMARY).collect())
}

/// Whether `c` is a decimal digit of any script (`\d` of a str pattern).
pub(super) fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && py::int::int(c.encode_utf8(&mut [0; 4])).is_some())
}

/// An integer a model wrote, kept as Python prints it (`str(int(digits))`), whatever its size: it is printed back
/// into proposal lines and logs, so it must not saturate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number(String);

impl Number {
    /// `int(text)`: the number a text of digits (any script, an optional sign, `_` between digits) names.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        py::int::int_text(text).map(Self)
    }

    /// `int(digits)` for a text the caller has checked to be digits.
    pub(super) fn of(digits: &str) -> Self {
        Self::parse(digits).expect("a text of digits is an integer")
    }

    /// The number as a place in a list (a unit number); `None` past `usize`.
    #[must_use]
    pub fn place(&self) -> Option<usize> {
        self.0.parse().ok()
    }

    /// The number as Python prints it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// `resolve_parts`: reported parts as handles. A checker may name a part by the line range `mem show s:<slug>`
/// prints (`12-30`), which is the part whose heading sits on the range's first line.
#[must_use]
pub fn resolve_parts(parts: &[String], text: &str) -> Vec<String> {
    let by_line: Vec<(usize, String)> = py::splitlines(text)
        .into_iter()
        .enumerate()
        .filter_map(|(n, line)| Some((n + 1, section_handle(line.strip_prefix("## ")?))))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for part in parts {
        let resolved = line_range_start(part)
            .and_then(|first| by_line.iter().find(|(n, _)| first.place() == Some(*n)))
            .map_or_else(|| part.clone(), |(_, handle)| handle.clone());
        if !out.contains(&resolved) {
            out.push(resolved);
        }
    }
    out
}

/// The first number of `re.fullmatch(r"(\d+)-\d+", part)`.
fn line_range_start(part: &str) -> Option<Number> {
    let (first, last) = part.split_once('-')?;
    let all_digits = |s: &str| !s.is_empty() && s.chars().all(is_digit);
    (all_digits(first) && all_digits(last)).then(|| Number::of(first))
}

/// The pieces of a text at its `## ` lines, each with its handle, in order (`re.split(r"^(?=## )")[1:]`). The text is
/// read as Python's `read_text` gives it: `\r\n` and a lone `\r` are line ends, so one that hides a heading is seen.
fn pieces(text: &str) -> Vec<(String, String)> {
    let text = py::universal_newlines(text);
    let mut starts = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        if line.starts_with("## ") {
            starts.push(at);
        }
        at += line.len() + 1;
    }
    starts.push(text.len());
    starts
        .windows(2)
        .map(|pair| {
            let piece = &text[pair[0]..pair[1]];
            let heading = py::splitlines(piece).first().map_or("", |line| &line[3..]);
            (section_handle(heading), piece.to_owned())
        })
        .collect()
}

/// `split_parts`: part handle to its exact text (heading line included, line ends as `\n`), in order of first
/// appearance; the frontmatter and anything before the first `## ` line are left out (nothing there is guarded, as in
/// Python), and a repeated handle keeps the last text.
#[must_use]
pub fn split_parts(text: &str) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for (handle, piece) in pieces(text) {
        match found.iter_mut().find(|(name, _)| *name == handle) {
            Some(entry) => entry.1 = piece,
            None => found.push((handle, piece)),
        }
    }
    found
}

/// Every text of each handle, in order (a repeated handle has several).
fn all_texts(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (handle, piece) in pieces(text) {
        found.entry(handle).or_default().push(piece);
    }
    found
}

/// `changed_outside`: the handles of the parts that differ between the two texts although they are not in
/// `allowed`, sorted. A fixer may touch only the parts its report lists.
///
/// Stricter than Python for a repeated handle: Python keeps the last text, so an edit to an earlier one goes
/// unseen. A synthesis can hold repeated handles (`mem check` reports them, the section writers refuse them, but a
/// hand edit can leave them), so here every text of the handle counts: any change, addition or removal among them
/// makes the handle changed. The driver treats it as a violation like any other; it cannot put it back, because
/// `mem synthesis edit` refuses a repeated handle.
#[must_use]
pub fn changed_outside(before: &str, after: &str, allowed: &[String]) -> Vec<String> {
    let (old, new) = (all_texts(before), all_texts(after));
    old.keys()
        .chain(new.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|h| old.get(*h) != new.get(*h) && !allowed.contains(h))
        .cloned()
        .collect()
}
