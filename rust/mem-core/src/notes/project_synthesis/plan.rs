//! The pure half of `mem project-synthesis add` (`syntheses/project.py`: `_bad_path`, `_check_paths`, `_clean_part`,
//! `_check_body`, `_merged`, `_frontmatter`, `_render_stamp`, `_parse_stamp`): from the texts to the file's new text.
//!
//! Every shape Python refuses, and every one this port does not judge exactly (a lone carriage return in the
//! frontmatter, a heading with an accent), is `Err` with the reason, and the command hands the call over before it
//! writes.

use super::super::synthesis::{bumped, handle_of, headings, vouched};
use crate::frontmatter;
use crate::py;
use crate::yaml::{self, Profile, Value};

pub(super) type Refused = &'static str;

/// Why a part is not written: Python's own refusal (its words, exit 2), or a shape this port does not judge.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Python(String),
    Unjudged(Refused),
}

impl From<Refused> for Refusal {
    fn from(why: Refused) -> Self {
        Refusal::Unjudged(why)
    }
}

fn refuse<T>(message: &str) -> Result<T, Refusal> {
    Err(Refusal::Python(message.to_owned()))
}

const PROJECT_DIR: &str = ".memory";
const NO_COMMIT: &str = "no-commit";

/// `_check_paths`: the clean list of paths (each once, in order) or the refusal. `tree` is the working tree's name;
/// `exists` says whether a path is in it (`Err` when the test fails in a way this port does not judge).
pub(super) fn covered(
    tree: &str,
    paths: &[String],
    exists: &dyn Fn(&str) -> Result<bool, Refused>,
) -> Result<Vec<String>, Refusal> {
    if paths.is_empty() {
        return refuse("a part must cover at least one path");
    }
    let mut clean: Vec<String> = Vec::new();
    for path in paths {
        if bad_path(path) {
            return refuse(&format!(
                "invalid path {}: relative, `/`-separated, no `,` or `|`, not in .memory/",
                py::repr::repr(path)
            ));
        }
        if !exists(path)? {
            return refuse(&format!(
                "the path {} does not exist in {tree}",
                py::repr::repr(path)
            ));
        }
        if !clean.contains(path) {
            clean.push(path.clone());
        }
    }
    Ok(clean)
}

/// `--paths`: the items between commas, stripped, the empty ones dropped.
pub(super) fn split_paths(arg: &str) -> Vec<String> {
    arg.split(',')
        .map(py::strip)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `_bad_path`.
pub(super) fn bad_path(p: &str) -> bool {
    if p.is_empty()
        || p != py::strip(p)
        || p.starts_with('/')
        || p.contains("//")
        || p.split('/').any(|part| part == "..")
        || p.contains([',', '|', '\\', '\n'])
    {
        return true;
    }
    // posixpath.normpath of a path with no `..`: the `.` and empty parts dropped
    let norm: Vec<&str> = p
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    norm.first() == Some(&PROJECT_DIR)
}

/// A heading and text that `_clean_part` accepts: the heading as written once squashed, its handle, the text.
pub(super) struct Cleaned {
    pub heading: String,
    pub handle: String,
    pub body: String,
}

/// `_clean_part` and `_check_body`.
pub(super) fn clean_part(heading: &str, body: &str) -> Result<Cleaned, Refusal> {
    let heading = py::squash(heading);
    if heading.starts_with('#') {
        return refuse("the heading must not start with `#`: the tool writes the `## `");
    }
    if !vouched(&heading) {
        return Err("a heading with a character Python's Unicode may read differently".into());
    }
    let handle = handle_of(&heading);
    if handle.is_empty() {
        return refuse("the heading has no letters or digits");
    }
    let body = body.replace("\r\n", "\n").trim_matches('\n').to_owned();
    check_body(&body)?;
    Ok(Cleaned {
        heading,
        handle,
        body,
    })
}

fn check_body(body: &str) -> Result<(), Refusal> {
    if body.is_empty() {
        return refuse("the text is empty");
    }
    let found = |text: &str| {
        let lines: Vec<&str> = text.split('\n').collect();
        headings(&lines, 3)
            .last()
            .map(|(_, heading)| (*heading).to_owned())
    };
    if found(&format!("---\nx: 1\n---\n{body}")).is_some() {
        return refuse("the text contains a `## ` heading: a part is one heading and its text");
    }
    if found(&format!("---\nx: 1\n---\n{body}\n## probe")).as_deref() != Some("probe") {
        return refuse("the text leaves a code fence open: close it");
    }
    if body
        .split('\n')
        .any(|line| is_stamp(line.trim_end_matches(py::is_space)))
    {
        return refuse("the text contains a stamp line: the tool writes the stamp");
    }
    Ok(())
}

/// What a stamp line says: the paths it covers and the commit (`None` for `no-commit`).
pub(super) struct Stamp {
    pub paths: Vec<String>,
    pub commit: Option<String>,
}

/// `_parse_stamp` as a test.
pub(super) fn is_stamp(line: &str) -> bool {
    parse_stamp(line).is_some()
}

/// `_parse_stamp`: `Covers: <paths> | updated <YYYY-MM-DD> at <12 hex digits or no-commit>`, the date real.
pub(super) fn parse_stamp(line: &str) -> Option<Stamp> {
    let rest = line.strip_prefix("Covers: ")?;
    let (paths, rest) = rest.split_once('|')?;
    let paths = paths.strip_suffix(' ')?;
    let rest = rest.strip_prefix(" updated ")?;
    let (date, commit) = rest.split_once(" at ")?;
    let hex = commit.len() == 12
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (!paths.is_empty() && is_date(date) && (hex || commit == NO_COMMIT)).then(|| Stamp {
        paths: paths.split(", ").map(str::to_owned).collect(),
        commit: hex.then(|| commit.to_owned()),
    })
}

/// `datetime.date.fromisoformat` for `YYYY-MM-DD`.
fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !shaped {
        return false;
    }
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    year >= 1 && (1..=last).contains(&day)
}

/// `_render_stamp`.
pub(super) fn stamp(paths: &[String], today: &str, commit: Option<&str>) -> String {
    format!(
        "Covers: {} | updated {today} at {}",
        paths.join(", "),
        commit.unwrap_or(NO_COMMIT)
    )
}

/// The part to write: its heading line, a blank, the text, a blank, the stamp.
pub(super) fn block(
    part: &Cleaned,
    paths: &[String],
    today: &str,
    commit: Option<&str>,
) -> Vec<String> {
    let mut lines = vec![format!("## {}", part.heading), String::new()];
    lines.extend(part.body.split('\n').map(str::to_owned));
    lines.push(String::new());
    lines.push(stamp(paths, today, commit));
    lines
}

/// `_frontmatter` and the new file: the frontmatter Python dumps for a title and two dates, a blank line, the part.
pub(super) fn fresh(name: &str, block: &[String], today: &str) -> Result<String, Refused> {
    if !is_date(today) {
        return Err("a day this port does not render");
    }
    let mut title = name.to_owned();
    title[..1].make_ascii_uppercase();
    Ok(format!(
        "---\ntitle: {title}\ncreated: '{today}'\nupdated: '{today}'\n---\n\n{}\n",
        block.join("\n")
    ))
}

/// `_parse` of a file that loads: the handle of each part and the line its heading is on. `Err` for a file Python
/// refuses (no title, a part with no stamp, an empty or repeated handle) or reads differently.
/// The lines of a file, and the line and handle of each of its parts.
type Parsed<'a> = (Vec<&'a str>, Vec<(usize, String)>);

fn parts_of<'a>(file: &str, text: &'a str) -> Result<Parsed<'a>, Refusal> {
    // `_check_frontmatter`, then `_parse_part` for each part in order: the first refusal is the one Python words
    let titled = match frontmatter::split(text) {
        None => false,
        Some(parts) if parts.head().contains('\r') => {
            return Err("a lone carriage return in the frontmatter".into());
        }
        Some(parts) => match yaml::load(&parts.head(), Profile::Safe) {
            Ok(Value::Map(pairs)) => pairs
                .iter()
                .any(|(k, v)| matches!((k, v), (Value::Str(k), Value::Str(_)) if k == "title")),
            Ok(_) => false,
            Err(_) => return Err("a frontmatter Python refuses".into()),
        },
    };
    if !titled {
        return refuse(&format!("{file}: no valid frontmatter with a title"));
    }
    let parts = frontmatter::split(text).ok_or("a file with no frontmatter")?;
    let lines: Vec<&str> = text.split('\n').collect();
    let first = text[..parts.end()].matches('\n').count();
    let found = headings(&lines, first);
    let mut handles: Vec<(usize, String)> = Vec::new();
    for (n, (at, heading)) in found.iter().enumerate() {
        let end = found.get(n + 1).map_or(lines.len(), |(next, _)| *next);
        let last = lines[at + 1..end]
            .iter()
            .map(|line| line.trim_end_matches('\r'))
            .rfind(|line| !py::strip(line).is_empty());
        if !last.is_some_and(|line| is_stamp(line)) {
            return refuse(&format!(
                "{file}: the part `{heading}` (line {}) does not end with a stamp",
                at + 1
            ));
        }
        if !vouched(heading) {
            return Err("a heading with a character Python's Unicode may read differently".into());
        }
        let handle = handle_of(heading);
        if handle.is_empty() || handles.iter().any(|(_, seen)| *seen == handle) {
            return refuse(&format!(
                "{file}: the heading `{heading}` (line {}) has an empty or repeated handle",
                at + 1
            ));
        }
        handles.push((*at, handle));
    }
    Ok((lines, handles))
}

/// `_merged`: the file's text with `block` in place of the part of `handle`, or after the last part when there is
/// none, and `updated` set to `today`.
pub(super) fn merged(
    file: &str,
    text: &str,
    handle: &str,
    block: &[String],
    today: &str,
) -> Result<String, Refusal> {
    let (lines, parts) = parts_of(file, text)?;
    let mut lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
    if let Some(n) = parts.iter().position(|(_, seen)| seen == handle) {
        let end = parts.get(n + 1).map_or(lines.len(), |(next, _)| *next);
        let replacement = block.iter().cloned().chain([String::new()]);
        lines.splice(parts[n].0..end, replacement);
    } else {
        while lines.last().is_some_and(|line| py::strip(line).is_empty()) {
            lines.pop();
        }
        lines.push(String::new());
        lines.extend(block.iter().cloned());
        lines.push(String::new());
    }
    Ok(bumped(&lines.join("\n"), today))
}

#[cfg(test)]
mod tests;
