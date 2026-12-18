//! The parts of a synthesis text (`syntheses/document.py` `load_one`, `_sections_of`) and the checks on a fixer's
//! change to them (`pipeline.py` `section_handle`, `resolve_parts`, `split_parts`, `changed_outside`).

use crate::frontmatter;
use crate::notes::synthesis::{
    broken_reason, handle_of, headings, is_relative, links, sources_line, unquoted_file,
};
use crate::py;
use std::collections::BTreeSet;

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

/// A synthesis text this port cannot judge as `document.load_one` does (a YAML error it cannot word, a lone carriage
/// return in the frontmatter): the caller hands the work to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unjudged;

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

/// `document.load_one(path).parts`: the sections of a synthesis text except the summary. A text that does not load
/// has none (the first section missing leaves the sections it has).
///
/// # Errors
/// [`Unjudged`] for a text whose load error this port cannot tell.
pub fn parts_of(text: &str) -> Result<Vec<Part>, Unjudged> {
    let all = match broken_reason(text).map_err(|_| Unjudged)? {
        None => sections_of(text),
        Some(reason) if reason.ends_with("the first section must be `## Summary`") => {
            sections_of(text)
        }
        Some(_) => Vec::new(),
    };
    Ok(all.into_iter().filter(|s| s.handle != SUMMARY).collect())
}

/// Whether `c` is a decimal digit of any script (`\d` of a str pattern).
pub(super) fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && py::int::int(c.encode_utf8(&mut [0; 4])).is_some())
}

/// `int(text)` for a text of digits: saturating past `i128`.
pub(super) fn number(digits: &str) -> i128 {
    py::int::int(digits).unwrap_or(i128::MAX)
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
            .and_then(|first| by_line.iter().find(|(n, _)| *n as i128 == first))
            .map_or_else(|| part.clone(), |(_, handle)| handle.clone());
        if !out.contains(&resolved) {
            out.push(resolved);
        }
    }
    out
}

/// The first number of `re.fullmatch(r"(\d+)-\d+", part)`.
fn line_range_start(part: &str) -> Option<i128> {
    let (first, last) = part.split_once('-')?;
    let all_digits = |s: &str| !s.is_empty() && s.chars().all(is_digit);
    (all_digits(first) && all_digits(last)).then(|| number(first))
}

/// `split_parts`: part handle to its exact text (heading line included), in order of first appearance; the
/// frontmatter and anything before the first `## ` line are left out, and a repeated handle keeps the last text.
#[must_use]
pub fn split_parts(text: &str) -> Vec<(String, String)> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        if line.starts_with("## ") {
            starts.push(at);
        }
        at += line.len() + 1;
    }
    starts.push(text.len());
    let mut found: Vec<(String, String)> = Vec::new();
    for pair in starts.windows(2) {
        let piece = &text[pair[0]..pair[1]];
        let heading = py::splitlines(piece).first().map_or("", |line| &line[3..]);
        let handle = section_handle(heading);
        match found.iter_mut().find(|(name, _)| *name == handle) {
            Some(entry) => piece.clone_into(&mut entry.1),
            None => found.push((handle, piece.to_owned())),
        }
    }
    found
}

/// `changed_outside`: the handles of the parts that differ between the two texts although they are not in
/// `allowed`, sorted. A fixer may touch only the parts its report lists.
#[must_use]
pub fn changed_outside(before: &str, after: &str, allowed: &[String]) -> Vec<String> {
    let (old, new) = (split_parts(before), split_parts(after));
    let get = |parts: &'_ [(String, String)], handle: &str| {
        parts
            .iter()
            .find(|(name, _)| name == handle)
            .map(|(_, text)| text.clone())
    };
    let handles: BTreeSet<&String> = old.iter().chain(&new).map(|(name, _)| name).collect();
    handles
        .into_iter()
        .filter(|h| get(&old, h) != get(&new, h) && !allowed.contains(h))
        .cloned()
        .collect()
}
