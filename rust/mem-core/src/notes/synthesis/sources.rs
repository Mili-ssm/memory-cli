//! Whether a part is one Python accepts (`syntheses/document.py` `validate_section`), for the parts this port can
//! judge: no reference in the body (no `[` before the closing line), no code, and a closing `Sources:` line of
//! ASCII whose citations hold. A part that is refused, or that this port cannot judge, gives `false` and the command
//! hands the call to Python, which says why.

use crate::py;
use crate::py::dates::iso_date;

const SOURCES: &str = "Sources:";

/// `[label](target)` as `document._LINK` finds it: the byte range of each match and its target.
fn links(line: &str) -> Vec<(std::ops::Range<usize>, &str)> {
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
fn is_relative(target: &str) -> bool {
    if target.starts_with('#') || target.starts_with("mailto:") {
        return false;
    }
    let mut chars = target.chars();
    let scheme = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
            == Some(':');
    !scheme
}

/// `document._number_problems` finds none: no `[3]` that is not the label of a link.
fn without_shown_number(line: &str) -> bool {
    !line.match_indices('[').any(|(at, _)| {
        let rest = &line[at + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        digits > 0 && rest[digits..].starts_with(']') && !rest[digits + 1..].starts_with(['(', '['])
    })
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `\bexperience (\d{4}-\d{2}-\d{2})\b` with a real date, in an ASCII text.
fn has_experience(loose: &str) -> bool {
    const WORD: &str = "experience ";
    let bytes = loose.as_bytes();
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
            && (at == 0 || !is_word(bytes[at - 1]))
            && bytes.get(from + 10).is_none_or(|b| !is_word(*b))
            && date.is_some_and(|d| iso_date(d).is_ok())
    })
}

/// `https://[^\s,;)\]]+` in an ASCII text.
fn has_bare_url(loose: &str) -> bool {
    loose.match_indices("https://").any(|(at, _)| {
        loose[at + 8..]
            .chars()
            .next()
            .is_some_and(|c| !py::is_space(c) && !matches!(c, ',' | ';' | ')' | ']'))
    })
}

/// `_has_citation`: a note link, a date of experience or an `https` URL.
fn has_citation(line: &str, found: &[(std::ops::Range<usize>, &str)], targets: usize) -> bool {
    let mut loose = String::new();
    let mut at = 0;
    for (range, _) in found {
        loose.push_str(&line[at..range.start]);
        at = range.end;
    }
    loose.push_str(&line[at..]);
    targets > 0
        || found
            .iter()
            .any(|(_, target)| target.starts_with("https://"))
        || has_experience(&loose)
        || has_bare_url(&loose)
}

/// Whether Python finds no problem in the part. `note_exists` says whether a relative link names a note of the
/// store (`_target_problem`); a link it cannot judge is a note that does not exist.
pub(super) fn accepts(text: &str, note_exists: &dyn Fn(&str) -> bool) -> bool {
    if text.contains(['`', '\r']) || text.contains("~~~") {
        return false;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(last) = lines.iter().rposition(|line| !py::strip(line).is_empty()) else {
        return false;
    };
    let line = lines[last];
    if !line.starts_with(SOURCES)
        || !line.is_ascii()
        || lines[..last].iter().any(|l| l.contains('['))
    {
        return false;
    }
    let found = links(line);
    let targets: Vec<&str> = found
        .iter()
        .map(|(_, target)| *target)
        .filter(|target| is_relative(target))
        .collect();
    without_shown_number(line)
        && has_citation(line, &found, targets.len())
        && targets.iter().all(|target| note_exists(target))
}

#[cfg(test)]
mod tests;
