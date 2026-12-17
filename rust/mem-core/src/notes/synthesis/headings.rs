//! The headings of a synthesis file as `syntheses/document.py` `_scan` reads them: the `## ` lines after the
//! frontmatter, outside fenced code, and the handle a heading gives.

use crate::py;
use crate::py::chars::is_assigned;
use unicode_normalization::UnicodeNormalization;

/// `document._H2` on a line: the heading of a `## ` line.
pub(super) fn heading_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("##")?;
    let heading = rest.strip_prefix(' ')?.trim_start_matches(' ');
    let starts_text = heading.chars().next().is_some_and(|c| !py::is_space(c));
    starts_text.then(|| py::strip(heading))
}

/// The marker of a fence line: three or more backticks or tildes after at most three spaces.
fn fence_marker(line: &str) -> Option<char> {
    let rest = line.trim_start_matches(' ');
    let marker = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    (line.len() - rest.len() <= 3 && rest.starts_with(&marker.to_string().repeat(3)))
        .then_some(marker)
}

/// `section_handle`: NFKD, the characters that are not ASCII dropped (`encode("ascii", "ignore")`), lower case, runs of
/// anything but `a-z0-9` as one hyphen. A character unassigned in Unicode 15.0 (Python 3.12's tables, which wrote the
/// existing stores) drops out before NFKD, whatever the newer tables of this build say, so every OS reads one handle.
pub(in crate::notes) fn handle_of(heading: &str) -> String {
    let mut handle = String::new();
    for c in heading
        .chars()
        .filter(|&c| is_assigned(c))
        .nfkd()
        .filter(char::is_ascii)
    {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            handle.push(c);
        } else if !handle.ends_with('-') {
            handle.push('-');
        }
    }
    handle.trim_matches('-').to_owned()
}

/// `_scan`: the index and heading of each `## ` line from line `first` on (`lines` split at `\n`), outside code.
pub(in crate::notes) fn headings<'a>(lines: &[&'a str], first: usize) -> Vec<(usize, &'a str)> {
    let mut fence: Option<char> = None;
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate().skip(first) {
        let line = line.trim_end_matches('\r');
        if let Some(marker) = fence_marker(line) {
            fence = if fence == Some(marker) {
                None
            } else {
                fence.or(Some(marker))
            };
        } else if fence.is_none()
            && let Some(heading) = heading_of(line)
        {
            found.push((index, heading));
        }
    }
    found
}

#[cfg(test)]
mod tests;
