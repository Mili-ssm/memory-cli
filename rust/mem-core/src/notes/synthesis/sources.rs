//! The problems of a part (`syntheses/document.py` `validate_section`), for the parts this port can judge: when the
//! text has `[` and non-ASCII text, only characters whose class this port knows (`chars.rs`). [`problems`] words each problem as Python does, in its order; [`check`] is the verdict an edit needs;
//! [`accepts`] only whether there is none. A part this port cannot judge is `Refused::Unjudged`: the command hands the call
//! to Python.

use super::code::without_code;
use super::references;
use super::section::Refused;
use crate::py;
use crate::py::chars::is_word;
use crate::py::dates::iso_date;
use std::path::PathBuf;

const NO_SOURCES: &str = "the part must end with a `Sources:` line citing a note link, an https URL or `experience <date>`";
const NO_CITATION: &str =
    "the `Sources:` line has no relative Markdown link to a note, https URL or `experience <date>`";

/// What a link target names (`document._resolved`, `_target_problem`): the file it resolves to and whether that is
/// a note of the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub path: PathBuf,
    pub state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    /// An existing note of the store.
    Note,
    /// Inside the store, but no note.
    Missing,
    /// Not inside the store.
    Outside,
}

const SOURCES: &str = "Sources:";
const UNJUDGED: &str = "a part this port does not judge";

/// `[label](target)` as `document._LINK` finds it: the byte range of each match and its target.
pub(crate) fn links(line: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = line[at..].find('[').map(|n| n + at) {
        match link_at(line, open) {
            Some((end, target)) => {
                found.push((open..end, target));
                at = end;
            }
            None => at = open + 1,
        }
    }
    found
}

/// The link that starts at the `[` at `open`: where it ends and its target.
fn link_at(line: &str, open: usize) -> Option<(usize, &str)> {
    let label_end = open + line[open..].find(']')?;
    let rest = line[label_end + 1..].strip_prefix('(')?;
    let length = rest.find(|c: char| c == ')' || py::is_space(c))?;
    (length > 0 && rest[length..].starts_with(')'))
        .then(|| (label_end + 2 + length + 1, &rest[..length]))
}

/// `units._relative`: not an anchor, a `mailto:` or a link with a scheme.
pub(crate) fn is_relative(target: &str) -> bool {
    if target.starts_with('#') || target.starts_with("mailto:") {
        return false;
    }
    let mut chars = target.chars();
    let scheme = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
            == Some(':');
    !scheme
}

/// `\bexperience (\d{4}-\d{2}-\d{2})\b` with a real date, in a text of known characters.
fn has_experience(loose: &str) -> bool {
    const WORD: &str = "experience ";
    loose.match_indices(WORD).any(|(at, _)| {
        let from = at + WORD.len();
        let date = loose.get(from..from + 10);
        let shaped = date.is_some_and(|d| {
            d.bytes().enumerate().all(|(n, b)| {
                if matches!(n, 4 | 7) {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        });
        shaped
            && !loose[..at].chars().next_back().is_some_and(is_word)
            && !loose[from + 10..].chars().next().is_some_and(is_word)
            && date.is_some_and(|d| iso_date(d).is_ok())
    })
}

/// `https://[^\s,;)\]]+` in a text of known characters.
fn has_bare_url(loose: &str) -> bool {
    loose.match_indices("https://").any(|(at, _)| {
        loose[at + 8..]
            .chars()
            .next()
            .is_some_and(|c| !py::is_space(c) && !matches!(c, ',' | ';' | ')' | ']'))
    })
}

/// `line` without its links (`_LINK.sub("", line)`).
fn without_links(line: &str, found: &[(std::ops::Range<usize>, &str)]) -> String {
    let mut loose = String::new();
    let mut at = 0;
    for (range, _) in found {
        loose.push_str(&line[at..range.start]);
        at = range.end;
    }
    loose.push_str(&line[at..]);
    loose
}

/// `_has_citation`: a note link, a date of experience or an `https` URL.
fn has_citation(line: &str, found: &[(std::ops::Range<usize>, &str)], targets: usize) -> bool {
    let loose = without_links(line, found);
    targets > 0
        || found
            .iter()
            .any(|(_, target)| target.starts_with("https://"))
        || has_experience(&loose)
        || has_bare_url(&loose)
}

/// `_synthesis_note_origin`: the origin of the note that summarizes a part, from the kinds of source its `Sources:`
/// line cites (`document.source_kinds`). `None` for a link whose path parts this port does not read as Python's
/// `Path` does (a backslash, a NUL, a leading `//`) or whose escapes it does not decode.
pub(super) fn note_origin(text: &str) -> Option<&'static str> {
    let line = super::section::sources_line(text).unwrap_or("");
    let found = links(line);
    let mut folders: Vec<String> = Vec::new();
    for (_, target) in found.iter().filter(|(_, target)| is_relative(target)) {
        let file = references::file_part(target)?;
        if file.contains(['\\', '\0']) || file.starts_with("//") && !file.starts_with("///") {
            return None;
        }
        let mut parts: Vec<&str> = file
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        if file.starts_with('/') {
            parts.insert(0, "/");
        }
        if let Some(&folder) = parts.len().checked_sub(3).and_then(|at| parts.get(at)) {
            folders.push(folder.to_owned());
        }
    }
    let loose = without_links(line, &found);
    let url = found
        .iter()
        .any(|(_, target)| target.starts_with("https://"))
        || has_bare_url(&loose);
    let seen = |name: &str| folders.iter().any(|folder| folder == name);
    Some(if url || seen("literature") {
        "literature"
    } else if seen("research") {
        "research"
    } else if has_experience(&loose) {
        "experience"
    } else {
        "literature"
    })
}

/// `document._number_problems`: each `[3]` outside code that is not the label of a link, as written, once. For a
/// text of known characters: no other digit than `0`-`9` is one.
fn shown_numbers(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in without_code(text).split('\n') {
        for (at, _) in line.match_indices('[') {
            let rest = &line[at + 1..];
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits > 0
                && rest[digits..].starts_with(']')
                && !rest[digits + 1..].starts_with(['(', '['])
            {
                let number = format!("[{}]", &rest[..digits]);
                if !found.contains(&number) {
                    found.push(number);
                }
            }
        }
    }
    found
        .into_iter()
        .map(|number| {
            format!(
                "{number} is how `mem show` prints a reference, not text to store: write the note's link in its place (`mem show <part> --stored` prints the part with its links)"
            )
        })
        .collect()
}

/// The message of the crash Python dies of (`Path.resolve` raises `ValueError`, which nothing catches there) when a
/// link target unquotes to a path with a NUL: refused here, with nothing written, whatever the Python version says.
const NUL_TARGET: &str =
    "a link target of the part unquotes to a path with a NUL byte (`%00`): remove the escape";

/// `Refused` for a path with a NUL, which no file can have.
fn no_nul(file: &str) -> Result<(), Refused> {
    if file.contains('\0') {
        return Err(Refused::Crash(NUL_TARGET));
    }
    Ok(())
}

/// The target of the reference `span` of `text`.
fn target_of<'a>(text: &'a str, span: &references::RefSpan) -> &'a str {
    &text[span.label_end + 2..span.end - 1]
}

/// `document._unlisted_problems` and `_orphan_problems` for a part with `[` in its body: the references on no
/// `Sources:` line and those with no sentence. `Unjudged` for a target this port cannot resolve, or one that a second unquoting would change.
fn reference_problems(
    text: &str,
    listed: &[PathBuf],
    resolve: &dyn Fn(&str) -> Option<Target>,
) -> Result<Vec<String>, Refused> {
    let found = references::parse(text);
    let mut every: Vec<&references::RefSpan> = found.refs.iter().collect();
    every.sort_by_key(|span| span.start);
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for span in &every {
        let file = references::unquoted_file(target_of(text, span));
        if seen.contains(&file) {
            continue;
        }
        // `_unlisted_problems` resolves the already unquoted `references()` target, which `_resolved` unquotes again.
        let again = references::unquoted_file(&file);
        no_nul(&again)?;
        if !listed.contains(&resolve(&again).ok_or(UNJUDGED)?.path) {
            out.push(format!(
                "reference {file} names a note that is not on the `Sources:` line: add the note to the `Sources:` line or remove the reference"
            ));
        }
        seen.push(file);
    }
    let mut seen: Vec<String> = Vec::new();
    for span in every
        .iter()
        .filter(|span| found.orphan_starts.contains(&span.start))
    {
        let file = references::unquoted_file(target_of(text, span));
        if !seen.contains(&file) {
            out.push(format!(
                "reference {file} has no sentence before it on its line: a reference stands after the sentence it supports, on the same line"
            ));
            seen.push(file);
        }
    }
    Ok(out)
}

/// The problems of a part, as `document.validate_section` words them and in its order. `resolve` gives what a link
/// target names (`None` for one this port cannot judge). `Unjudged` for a part this port cannot judge.
pub(super) fn problems(
    text: &str,
    resolve: &dyn Fn(&str) -> Option<Target>,
) -> Result<Vec<String>, Refused> {
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(last) = lines.iter().rposition(|line| !py::strip(line).is_empty()) else {
        return Ok(vec![NO_SOURCES.to_owned()]);
    };
    let line = lines[last];
    let closed = line.starts_with(SOURCES);
    let linked = lines[..last].iter().any(|l| l.contains('['));
    let mut out = shown_numbers(text);
    if !closed {
        out.push(NO_SOURCES.to_owned());
        return Ok(out);
    }
    let found = links(line);
    let targets: Vec<&str> = found
        .iter()
        .map(|(_, target)| *target)
        .filter(|target| is_relative(target))
        .collect();
    if !has_citation(line, &found, targets.len()) {
        out.push(NO_CITATION.to_owned());
        return Ok(out);
    }
    let named = targets
        .iter()
        .map(|t| {
            let file = references::unquoted_file(t);
            no_nul(&file)?;
            resolve(&file).ok_or(Refused::Unjudged(UNJUDGED))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if linked {
        let listed: Vec<PathBuf> = named.iter().map(|n| n.path.clone()).collect();
        out.extend(reference_problems(text, &listed, resolve)?);
    }
    for (target, named) in targets.iter().zip(&named) {
        match named.state {
            State::Note => {}
            State::Missing => out.push(format!(
                "source {target} is not an existing note of the store"
            )),
            State::Outside => out.push(format!("source {target} points outside the store")),
        }
    }
    Ok(out)
}

/// `document.validate_section` as the verdict of an edit: `Ok` for a part with no problem, the problems joined as
/// Python joins them, or `Unjudged`.
pub(super) fn check(text: &str, resolve: &dyn Fn(&str) -> Option<Target>) -> Result<(), Refused> {
    match problems(text, resolve) {
        Ok(found) if found.is_empty() => Ok(()),
        Ok(found) => Err(Refused::Message(found.join("; "))),
        Err(refused) => Err(refused),
    }
}

/// Whether Python finds no problem in the part. `resolve` gives the file a relative link names when it is an
/// existing note of the store, `None` for a link it cannot judge or that names none.
pub(super) fn accepts(text: &str, resolve: &dyn Fn(&str) -> Option<PathBuf>) -> bool {
    let notes = |target: &str| {
        resolve(target).map(|path| Target {
            path,
            state: State::Note,
        })
    };
    check(text, &notes).is_ok()
}

#[cfg(test)]
mod tests;
