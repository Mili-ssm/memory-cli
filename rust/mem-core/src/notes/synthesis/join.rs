//! What `mem synthesis integrate` does to the text of a part and of its file (`commands/integrate.py` `_new_text`,
//! `syntheses/edit.py` `apply_part_text`), for the `append` and `unit N` rows: all in memory.

use super::FOLDER;
use super::change::{self, Added};
use super::reference::{check_in, note_path};
use super::section::{self, Refused};
use super::sources;
use crate::frontmatter;
use std::path::Path;

/// Whether the part's closing `Sources:` line lists `target` already (listed by target: the same note under another
/// label is not listed twice).
pub(in crate::notes) fn is_listed(text: &str, target: &str) -> bool {
    section::sources_line(text).is_some_and(|line| line.contains(&format!("({target})")))
}

/// `append_text(text, add, store=root)`: the part's text with `add` at its end, before its `Sources:` line, or the
/// message of the `ValueError` Python raises. `None` for a shape this port does not judge.
pub(in crate::notes) fn append_claim(
    root: &Path,
    text: &str,
    add: &str,
) -> Option<Result<String, String>> {
    match section::appended(text, add, false, &check_in(root)) {
        Ok(new) => Some(Ok(new)),
        Err(Refused::Message(why)) => Some(Err(why)),
        Err(Refused::Unjudged(_) | Refused::Crash(_)) => None,
    }
}

/// `document.validate_section(text, root)` finds no problem. `false` also for a part this port does not judge.
pub(in crate::notes) fn is_accepted(root: &Path, text: &str) -> bool {
    sources::accepts(text, &|target| note_path(root, target))
}

/// `change_references(text, root/syntheses, [(unit, "add", target)])` (see [`change::add_reference`]) and, for the
/// text it gives, `validate_section`: the reference added, or the reason Python refuses, which is the reason of the
/// proposal or the problems of the new text joined by `; `. `None` for a part or a link this port does not judge.
pub(in crate::notes) fn with_reference(
    root: &Path,
    text: &str,
    unit: usize,
    target: &str,
) -> Option<Added> {
    match change::add_reference(&root.join(FOLDER), text, unit, target)? {
        Added::Text(new) => match check_in(root)(&new) {
            Ok(()) => Some(Added::Text(new)),
            Err(Refused::Message(problems)) => Some(Added::Refused(problems)),
            Err(Refused::Unjudged(_) | Refused::Crash(_)) => None,
        },
        refused @ Added::Refused(_) => Some(refused),
    }
}

/// `prepare_add` of `syntheses/edit.py` for a file that loads: the file's text with `## heading` and `body` added and
/// `updated:` set to `today`. `None` for every refusal of Python's and every shape this port does not judge.
pub(in crate::notes) fn with_section(
    root: &Path,
    file: &str,
    (heading, body): (&str, &str),
    today: &str,
) -> Option<String> {
    section::add(file, (heading, body), today, &check_in(root))
        .ok()
        .map(|edited| edited.text)
}

/// `apply_part_text`: the file with the body of the section `handle` replaced by `new`; every other byte stays.
/// `None` for a file this port does not read or a section it does not find.
pub(in crate::notes) fn apply_part_text(file: &str, handle: &str, new: &str) -> Option<String> {
    let doc = section::parse(file).ok()?;
    let target = doc.sections.iter().find(|s| s.handle == handle)?;
    let region = doc.lines[target.heading + 1..target.end].join("\n");
    let old = region.trim_matches('\n');
    let at = region.find(old)?;
    let replaced = format!("{}{new}{}", &region[..at], &region[at + old.len()..]);
    let mut lines: Vec<&str> = doc.lines[..=target.heading].to_vec();
    lines.push(&replaced);
    lines.extend(&doc.lines[target.end..]);
    Some(lines.join("\n"))
}

/// `_set_part_of`: the note with `part_of` and `part_of_hash` set last in its frontmatter; `None` without one.
pub(in crate::notes) fn set_part_of(text: &str, part_of: &str, digest: &str) -> Option<String> {
    let parts = frontmatter::split(text)?;
    let head = parts.head();
    let mut lines: Vec<&str> = head.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines.retain(|line| !line.starts_with("part_of:") && !line.starts_with("part_of_hash:"));
    let part_of = format!("part_of: \"{part_of}\"");
    let digest = format!("part_of_hash: \"{digest}\"");
    lines.extend([part_of.as_str(), digest.as_str()]);
    let head: String = lines.iter().flat_map(|line| [*line, "\n"]).collect();
    Some(frontmatter::join(&head, parts.body, Some(&parts)))
}

#[cfg(test)]
mod tests {
    use super::apply_part_text;

    const FILE: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-01-01'\nupdated: '2026-01-01'\n---\n\n## Summary\n\nS.\n\n## One\n\nOld.\n\n## Two\n\nT.\n";

    #[test]
    fn only_the_body_of_the_section_is_replaced() {
        let edited = apply_part_text(FILE, "one", "Old. New.").expect("found");
        assert_eq!(edited, FILE.replace("\nOld.\n", "\nOld. New.\n"));
    }

    #[test]
    fn the_blank_lines_around_the_body_stay() {
        let spaced = FILE.replace("## One\n\nOld.\n\n", "## One\n\n\nOld.\n\n\n");
        let edited = apply_part_text(&spaced, "one", "N.").expect("found");
        assert_eq!(edited, spaced.replace("Old.", "N."));
    }

    #[test]
    fn a_missing_section_is_none() {
        assert!(apply_part_text(FILE, "three", "N.").is_none());
    }
}
