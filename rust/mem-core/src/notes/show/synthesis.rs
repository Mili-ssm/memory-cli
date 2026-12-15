//! `mem show s:HANDLE[#SECTION]` (`commands/read.py`: `_synthesis_block`, `_synthesis_section_block`,
//! `_synthesis_body_lines`; `document.split_ref`, `document.path_of`): a synthesis printed whole (its outline with
//! line ranges, its outline, chosen sections or the file), or one of its sections.
//!
//! Python prints a reader's form of the file (`document.shown_file`: a reference as `[n]`). This port prints the
//! file as stored, so a call that would differ (a file with a link, without `--stored`) is [`Answer::Defer`]; so is
//! a file that does not load cleanly, which Python words itself.

use super::{Mode, headings, outline_ranges, sections};
use crate::frontmatter;
use crate::notes::synthesis::{is_handle, load_one};
use std::path::Path;

/// The flags of `mem show` a synthesis reads besides the [`Mode`].
#[derive(Debug, Clone, Copy)]
pub struct Flags {
    /// `--all`: the whole file, not its outline.
    pub all: bool,
    /// `--stored`: references as stored.
    pub stored: bool,
}

/// What showing one `s:` argument gives.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// The output block.
    Block(String),
    /// Nothing to show: the message for stderr (without `mem: `) and the block of `(not found)`.
    Missing { message: String, block: String },
    /// Python must answer, for this reason.
    Defer(&'static str),
}

/// `document.split_ref`: the synthesis handle and the section handle, if any.
fn split_ref(reference: &str) -> (&str, Option<&str>) {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    match name.split_once('#') {
        Some((handle, section)) => (handle, Some(section).filter(|s| !s.is_empty())),
        None => (name, None),
    }
}

fn missing(reference: &str, message: String) -> Answer {
    Answer::Missing {
        message,
        block: format!("== {reference}\n(not found)"),
    }
}

/// The lines a whole synthesis prints after its header (`_synthesis_body_lines`); `first` is the number of lines
/// of the frontmatter.
fn body_lines(lines: &[&str], first: usize, mode: &Mode, flags: Flags) -> Vec<String> {
    let body = &lines[first..];
    if mode.outline && !mode.ranges {
        return headings(body)
            .into_iter()
            .map(|(i, _)| format!("{}: {}", first + 1 + i, body[i]))
            .collect();
    }
    if !mode.sections.is_empty() && !mode.outline {
        return sections(body, &mode.sections);
    }
    if flags.all && !mode.outline {
        return lines.iter().map(|l| (*l).to_owned()).collect();
    }
    outline_ranges(body, first + 1)
}

/// `_synthesis_block` for the argument `reference` (`s:<h>` or `s:<h>#<section>`).
#[must_use]
pub fn synthesis_block(root: &Path, reference: &str, mode: &Mode, flags: Flags) -> Answer {
    let (handle, section) = split_ref(reference);
    let not_found = || missing(reference, format!("no synthesis {reference}"));
    if !is_handle(handle) {
        return not_found();
    }
    let Ok(found) = load_one(root, handle) else {
        return Answer::Defer(
            "a synthesis file that does not load cleanly: Python words the problem",
        );
    };
    let Some((loaded, text)) = found else {
        return not_found();
    };
    if !flags.stored && text.contains("](") {
        return Answer::Defer(
            "a synthesis with links shown in the reader's form (`[n]` references)",
        );
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if let Some(section) = section {
        let Some(found) = loaded.sections.iter().find(|s| s.handle == section) else {
            return missing(reference, format!("no section {section} in s:{handle}"));
        };
        let start = found.line - 1;
        let stop = loaded
            .sections
            .iter()
            .find(|s| s.line > found.line)
            .map_or(lines.len(), |next| next.line - 1);
        let mut out = vec![format!("== s:{handle}#{section}")];
        out.extend(lines[start..stop].iter().map(|l| (*l).to_owned()));
        return Answer::Block(out.join("\n").trim_end_matches('\n').to_owned());
    }
    let Some(parts) = frontmatter::split(&text) else {
        return Answer::Defer("a synthesis file without frontmatter");
    };
    let first = text[..parts.end()].matches('\n').count();
    let mut out = vec![format!("== s:{handle}")];
    out.extend(body_lines(&lines, first, mode, flags));
    Answer::Block(out.join("\n").trim_end_matches('\n').to_owned())
}

#[cfg(test)]
mod tests {
    use super::split_ref;

    #[test]
    fn a_reference_splits_at_the_first_hash_and_an_empty_section_is_none() {
        assert_eq!(split_ref("s:a"), ("a", None));
        assert_eq!(split_ref("s:a#b"), ("a", Some("b")));
        assert_eq!(split_ref("s:a#"), ("a", None));
        assert_eq!(split_ref("s:a#b#c"), ("a", Some("b#c")));
    }
}
