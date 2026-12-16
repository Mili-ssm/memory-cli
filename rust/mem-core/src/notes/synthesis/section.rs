//! The section edits of a synthesis (`syntheses/edit.py` `prepare_add`, `append_text`, `_replace`, `_bump`): from the
//! file's text and the new text to the file's new text, all in memory.
//!
//! Only what Python accepts and this port reproduces exactly gives a new text. A refusal of Python's is
//! [`Refused::Message`] (its words, which the command prints), and a shape this port does not judge (a carriage
//! return, a heading with an accent, a heading inside code) is [`Refused::Unjudged`]: the command hands the call over
//! before it writes.

use super::covered::{Unjudged, topics_of};
use super::headings::{handle_of, headings, vouched};
use crate::frontmatter;
use crate::py;
use crate::py::repr::repr_str;

pub(super) const SUMMARY: &str = "summary";
/// Why an edit hands the call over when the file does not load as this port reads it ([`Refused::Unjudged`]); a
/// caller that can word Python's error for a file that does not load tells them apart by this text.
pub(super) const UNREAD: &str = "a file Python reads differently";
const SOURCES: &str = "Sources:";

/// Why an edit gives no text.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::notes) enum Refused {
    /// Python refuses, with this message (`ValueError`).
    Message(String),
    /// This port does not judge the case: Python may accept or refuse.
    Unjudged(&'static str),
}

impl From<&'static str> for Refused {
    fn from(why: &'static str) -> Self {
        Refused::Unjudged(why)
    }
}

fn refuse<T>(message: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::Message(message.into()))
}

/// Whether a part is one Python accepts (`document.validate_section`): `Err` words its problems.
pub(in crate::notes) type Check<'a> = &'a dyn Fn(&str) -> Result<(), Refused>;

/// One section of the file: its handle, the lines it spans and its text without the surrounding blank lines.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Section {
    pub handle: String,
    /// The heading as written.
    pub title: String,
    /// Index of the heading line, and of the line after the section's last one.
    pub heading: usize,
    pub end: usize,
    pub text: String,
}

/// A synthesis file Python loads without error, cut at `\n` into lines and sections.
#[derive(Debug)]
pub(super) struct Doc<'a> {
    pub lines: Vec<&'a str>,
    pub sections: Vec<Section>,
}

/// `load_one` and `_sections_of`: the sections of a file that loads. `Unjudged` for a file Python reads
/// differently or refuses: one with a carriage return or a heading with an accent.
pub(super) fn parse(text: &str) -> Result<Doc<'_>, Unjudged> {
    if text.contains('\r') {
        return Err(Unjudged);
    }
    parse_with_carriage_returns(text)
}

/// [`parse`] for a file that may hold carriage returns, which Python keeps in the lines and the sections' text (it
/// splits at `\n` only and drops a line's trailing `\r` for the heading and fence tests): for a caller that reads
/// the handles and headings, not what stands in a section's text.
pub(super) fn parse_with_carriage_returns(text: &str) -> Result<Doc<'_>, Unjudged> {
    topics_of(text)?;
    let parts = frontmatter::split(text).ok_or(Unjudged)?;
    let first = text[..parts.end()].matches('\n').count();
    let lines: Vec<&str> = text.split('\n').collect();
    let found = headings(&lines, first);
    if found.iter().any(|(_, heading)| !vouched(heading)) {
        return Err(Unjudged);
    }
    let sections = found
        .iter()
        .enumerate()
        .map(|(n, (at, heading))| {
            let end = found.get(n + 1).map_or(lines.len(), |(next, _)| *next);
            Section {
                handle: handle_of(heading),
                title: (*heading).to_owned(),
                heading: *at,
                end,
                text: lines[at + 1..end].join("\n").trim_matches('\n').to_owned(),
            }
        })
        .collect();
    Ok(Doc { lines, sections })
}

/// `_bump`: the file with the first `updated:` line of its frontmatter set to `today`.
pub(in crate::notes) fn bumped(text: &str, today: &str) -> String {
    let Some(parts) = frontmatter::split(text) else {
        return text.to_owned();
    };
    let (head, rest) = text.split_at(parts.end());
    let mut out = String::with_capacity(text.len() + 16);
    let mut done = false;
    for line in head.split_inclusive('\n') {
        // `^updated:[ \t]*[^\r\n]*(?=\r?$)`: the value runs to the line end or a CR just before it, which is kept;
        // a line with a CR elsewhere does not match, and the search goes on
        let content = line.strip_suffix('\n').unwrap_or(line);
        let value_end = content.strip_suffix('\r').map_or(content.len(), str::len);
        if !done && content.starts_with("updated:") && !content[..value_end].contains('\r') {
            out.push_str("updated: '");
            out.push_str(today);
            out.push('\'');
            out.push_str(&line[value_end..]);
            done = true;
        } else {
            out.push_str(line);
        }
    }
    out + rest
}

/// What `prepare_add` and `_replace` give: the file's new text and the handle of the section it writes.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Edited {
    pub text: String,
    pub handle: String,
}

/// The title of a line `document._H2` takes for a heading: `## ` and a title that starts with a non-space.
fn heading_title(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("##")?;
    let title = rest.strip_prefix(' ')?.trim_start_matches(' ');
    let title = title.trim_end_matches(py::is_space);
    title
        .chars()
        .next()
        .is_some_and(|c| !py::is_space(c))
        .then_some(title)
}

/// `_check_body`: the text holds no `## ` line outside code. A text with a fence or a carriage return and a line
/// that starts with `##` is not judged, nor is a `##` line that is no heading (Python takes it as text).
fn without_headings(text: &str) -> Result<(), Refused> {
    let marked = |line: &&str| line.starts_with("##");
    if !text.split('\n').any(|line| marked(&line)) {
        return Ok(());
    }
    if text.contains(['\r']) || text.contains("```") || text.contains("~~~") {
        return Err("a heading-like line beside code".into());
    }
    match text.split('\n').find_map(heading_title) {
        Some(title) => refuse(format!(
            "the text contains a `## {title}` heading: a section is one heading and its text"
        )),
        None => Err("a line that starts with two hashes".into()),
    }
}

/// `edit._clean`: the text without its line ends at both ends.
fn cleaned(text: &str) -> &str {
    text.trim_matches('\n')
}

/// `prepare_add`: the file with `## heading` and the text added, after `check` found the part a good one
/// (`document.validate_section`).
pub(super) fn add(
    file: &str,
    (heading, body): (&str, &str),
    today: &str,
    check: Check,
) -> Result<Edited, Refused> {
    if !py::strip(body).is_empty() {
        check(body)?; // `_synthesis_require_valid_section`: a blank text has no problem, only the empty-text refusal
    }
    let doc = parse_with_carriage_returns(file).map_err(|_| UNREAD)?;
    let heading = py::squash(heading);
    if !vouched(&heading) {
        return Err("a heading with a character Python's Unicode may read differently".into());
    }
    let handle = handle_of(&heading);
    if handle.is_empty() {
        return refuse("the heading has no letters or digits");
    }
    if doc.sections.iter().any(|section| section.handle == handle) {
        return refuse(format!(
            "a section with the handle '{handle}' already exists"
        ));
    }
    let text = cleaned(body);
    if text.is_empty() {
        return refuse("the section text is empty");
    }
    without_headings(text)?;
    let mut base = file.to_owned();
    if !base.ends_with('\n') {
        base.push('\n');
    }
    if !base.ends_with("\n\n") {
        base.push('\n');
    }
    for piece in ["## ", &heading, "\n\n", text, "\n"] {
        base.push_str(piece);
    }
    Ok(Edited {
        text: bumped(&base, today),
        handle,
    })
}

/// `document._sources_line`: the last line that is not blank, when it opens with `Sources:`.
pub(super) fn sources_line(text: &str) -> Option<&str> {
    let last = text
        .split('\n')
        .rev()
        .find(|line| !py::strip(line).is_empty())?;
    last.starts_with(SOURCES).then_some(last)
}

/// `_without_sources`: the text without its closing `Sources:` line (`src`), and without the line ends around.
fn without_sources(text: &str, src: Option<&str>) -> String {
    if src.is_none() {
        return text.trim_matches('\n').to_owned();
    }
    let mut lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
    while lines.last().is_some_and(|line| py::strip(line).is_empty()) {
        lines.pop();
    }
    lines.pop();
    lines.join("\n").trim_matches('\n').to_owned()
}

/// Whether the text at `rest` opens an entry of a `Sources:` line: `[`, `experience` as a word, `http://` or `https://`.
fn opens_entry(rest: &str) -> bool {
    let word = |after: &str| !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    rest.starts_with('[')
        || rest.starts_with("http://")
        || rest.starts_with("https://")
        || rest.strip_prefix("experience").is_some_and(word)
}

/// `re.split(r",\s*(?=\[|experience\b|https?://)", line)` for an ASCII line.
fn entries(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    for (at, _) in line.match_indices(',') {
        let rest = line[at + 1..].trim_start_matches(py::is_space);
        if opens_entry(rest) {
            found.push(&line[start..at]);
            start = line.len() - rest.len();
        }
    }
    found.push(&line[start..]);
    found
}

/// `_new_source_items`: the entries of the new `Sources:` line the section's own line does not hold yet.
fn new_source_items(old_src: Option<&str>, new_src: Option<&str>) -> Vec<String> {
    let Some(new_src) = new_src.filter(|line| !line.is_empty()) else {
        return Vec::new();
    };
    let have = old_src.unwrap_or("");
    let listed = py::strip(new_src.strip_prefix(SOURCES).unwrap_or(new_src));
    entries(listed)
        .into_iter()
        .map(py::strip)
        .filter(|item| !item.is_empty() && !have.contains(item))
        .map(str::to_owned)
        .collect()
}

/// `_merged_sources`.
fn merged_sources(old_src: Option<&str>, items: &[String]) -> Option<String> {
    match old_src {
        Some(old) => Some(items.iter().fold(
            old.trim_end_matches(py::is_space).to_owned(),
            |all, item| format!("{all}, {item}"),
        )),
        None => (!items.is_empty()).then(|| format!("{SOURCES} {}", items.join(", "))),
    }
}

/// `append_text`: the section's text with `text` added at its end, before its `Sources:` line.
pub(super) fn appended(
    section: &str,
    text: &str,
    summary: bool,
    check: Check,
) -> Result<String, Refused> {
    let text = cleaned(text);
    if text.is_empty() {
        return refuse("the text to append is empty");
    }
    without_headings(text)?;
    let (old_src, new_src) = (sources_line(section), sources_line(text));
    if [old_src, new_src]
        .iter()
        .flatten()
        .any(|line| !line.is_ascii())
    {
        return Err("a Sources line with an accent".into());
    }
    let main = without_sources(section, old_src);
    let added = without_sources(text, new_src);
    let items = new_source_items(old_src, new_src);
    let src = merged_sources(old_src, &items);
    if added.is_empty() && items.is_empty() {
        return refuse("the text to append adds nothing");
    }
    let parts: Vec<String> = [Some(main), Some(added), src]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    let joined = parts.join("\n\n");
    if !summary {
        check(&joined)?;
    }
    Ok(joined)
}

/// The one section `handle` of a file that loads (`_target`), or Python's refusal.
fn target_of<'a>(doc: &'a Doc, name: &str, handle: &str) -> Result<&'a Section, Refused> {
    let quoted = || {
        let mut out = String::new();
        repr_str(&mut out, handle);
        out
    };
    let mut named = doc
        .sections
        .iter()
        .filter(|section| section.handle == handle);
    let Some(target) = named.next() else {
        return refuse(format!("no section {} in s:{name}", quoted()));
    };
    if named.next().is_some() {
        return refuse(format!(
            "the handle {} is repeated in s:{name}: rename one heading first",
            quoted()
        ));
    }
    Ok(target)
}

/// `_replace`: the file with the text of `target` replaced by `new`.
fn replaced(doc: &Doc, target: &Section, new: &str, (handle, today): (&str, &str)) -> Edited {
    let mut lines: Vec<&str> = doc.lines[..=target.heading].to_vec();
    lines.push("");
    lines.extend(new.split('\n'));
    lines.push("");
    lines.extend(&doc.lines[target.end..]);
    Edited {
        text: bumped(&lines.join("\n"), today),
        handle: handle.to_owned(),
    }
}

/// `append_section`: the file with `text` added at the end of the section `handle` of the synthesis `name`. `check` as in [`add`].
pub(super) fn append(
    file: &str,
    (name, handle, body): (&str, &str, &str),
    today: &str,
    check: Check,
) -> Result<Edited, Refused> {
    let doc = parse_with_carriage_returns(file).map_err(|_| UNREAD)?;
    let target = target_of(&doc, name, handle)?;
    let new = appended(&target.text, body, handle == SUMMARY, check)?;
    Ok(replaced(&doc, target, &new, (handle, today)))
}

/// The guards of `edit_section` over the old and the new text of the part.
pub(in crate::notes) type Guard<'a> = &'a dyn Fn(&str, &str) -> Result<(), Refused>;

/// `_synthesis_edit` and `edit_section`: the file with the text of the section `handle` replaced by `body`. `check`
/// as in [`add`] (not for the summary); `guard` judges the old and the new text, after the new one is known to be
/// a text with no heading.
pub(super) fn edit(
    file: &str,
    (name, handle, body): (&str, &str, &str),
    today: &str,
    (check, guard): (Check, Guard),
) -> Result<Edited, Refused> {
    if handle != SUMMARY && !py::strip(body).is_empty() {
        check(body)?; // `_synthesis_require_valid_section`
    }
    let doc = parse(file).map_err(|_| UNREAD)?;
    let target = target_of(&doc, name, handle)?;
    let text = cleaned(body);
    if text.is_empty() {
        return refuse("the section text is empty");
    }
    without_headings(text)?;
    guard(&target.text, text)?;
    Ok(replaced(&doc, target, text, (handle, today)))
}

/// `_section_lines`: the index of the one section `handle` of a file that loads, or Python's refusal. The summary
/// is refused as the section of a rename or a removal.
fn lone_section(doc: &Doc, name: &str, handle: &str) -> Result<usize, Refused> {
    let quoted = || {
        let mut out = String::new();
        repr_str(&mut out, handle);
        out
    };
    let mut named = doc
        .sections
        .iter()
        .enumerate()
        .filter(|(_, section)| section.handle == handle);
    let Some((at, _)) = named.next() else {
        return refuse(format!("no section {} in s:{name}", quoted()));
    };
    if named.next().is_some() {
        return refuse(format!(
            "the handle {} is repeated in s:{name}: rename one heading by hand",
            quoted()
        ));
    }
    if handle == SUMMARY {
        return refuse("the summary cannot be renamed or removed");
    }
    Ok(at)
}

/// `renamed_section`: the file with the heading of the section `handle` of the synthesis `name` replaced by
/// `heading`; the text stays. The edited handle is the new one.
pub(super) fn renamed(
    file: &str,
    (name, handle): (&str, &str),
    heading: &str,
    today: &str,
) -> Result<Edited, Refused> {
    let doc = parse_with_carriage_returns(file).map_err(|_| UNREAD)?;
    let at = lone_section(&doc, name, handle)?;
    let heading = py::squash(heading);
    if !vouched(&heading) {
        return Err("a heading with a character Python's Unicode may read differently".into());
    }
    let new = handle_of(&heading);
    if new.is_empty() {
        return refuse("the heading has no letters or digits");
    }
    let taken = doc.sections.iter().any(|section| section.handle == new);
    if new == SUMMARY || (new != handle && taken) {
        return refuse(format!("a section with the handle '{new}' already exists"));
    }
    // a heading line that ends in a carriage return keeps it
    let at_heading = doc.sections[at].heading;
    let ending = if doc.lines[at_heading].ends_with('\r') {
        "\r"
    } else {
        ""
    };
    let line = format!("## {heading}{ending}");
    let mut lines = doc.lines.clone();
    lines[at_heading] = &line;
    Ok(Edited {
        text: bumped(&lines.join("\n"), today),
        handle: new,
    })
}

/// `without_section`: the file with the heading and the text of the section `handle` taken out; every other byte stays.
pub(super) fn without(
    file: &str,
    (name, handle): (&str, &str),
    today: &str,
) -> Result<String, Refused> {
    let doc = parse_with_carriage_returns(file).map_err(|_| UNREAD)?;
    let at = lone_section(&doc, name, handle)?;
    let target = &doc.sections[at];
    let mut lines = doc.lines.clone();
    lines.drain(target.heading..target.end);
    if at + 1 == doc.sections.len() {
        // the last one: the file ends with the text before it and one newline
        while lines.len() > 1
            && lines[lines.len() - 1].is_empty()
            && lines[lines.len() - 2].is_empty()
        {
            lines.pop();
        }
    }
    Ok(bumped(&lines.join("\n"), today))
}

#[cfg(test)]
mod tests;
