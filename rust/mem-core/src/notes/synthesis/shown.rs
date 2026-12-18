//! A synthesis as a reader gets it (`syntheses/document.py` `shown` and `shown_file`): a reference that follows its
//! sentence becomes `[n]`, the place of its note on the part's `Sources:` line; one inside a sentence keeps its label
//! followed by `[n]`; a reference to a note that is not on that line keeps only its label. Each note link of the
//! `Sources:` line is preceded by its number. Everything else stays as stored, line breaks included.

use super::headings::headings;
use super::references::{self, RefSpan, is_ref, link_at};
use crate::frontmatter;
use crate::py;
use crate::py::quote::unquote;
use std::collections::HashMap;

/// `posixpath.normpath`: leading slashes are kept (one stays one, two stay two, more become one).
fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let slashes = path.chars().take_while(|c| *c == '/').count();
    let lead = match slashes {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if slashes > 0 && parts.is_empty() => {}
            _ => parts.push(part),
        }
    }
    let joined = format!("{lead}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// `units._note_key`: the normalized path of the unquoted file part of a link target.
fn note_key(target: &str) -> String {
    let file = unquote(target.split('#').next().unwrap_or(""));
    normpath(&unquote(&file))
}

/// The `[label](target)` links of a line as (start, end, target), `units._REF_LINK.finditer`.
fn links(line: &str) -> Vec<(usize, usize, &str)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = line[at..].find('[').map(|i| at + i) {
        match link_at(line, open) {
            Some((end, target)) => {
                found.push((open, end, target));
                at = end;
            }
            None => at = open + 1,
        }
    }
    found
}

/// `document._sources_line`: the last line with text, when it starts with `Sources:`.
fn sources_line(text: &str) -> Option<&str> {
    let last = text
        .rsplit('\n')
        .find(|line| !py::strip(line).is_empty())
        .unwrap_or("");
    last.starts_with("Sources:").then_some(last)
}

/// `document.source_numbers`: the place (from 1) of each note on a part's `Sources:` line, by its key.
fn source_numbers(text: &str) -> HashMap<String, usize> {
    let mut found = HashMap::new();
    for (_, _, target) in links(sources_line(text).unwrap_or("")) {
        if is_ref(target) {
            let place = found.len() + 1;
            found.entry(note_key(target)).or_insert(place);
        }
    }
    found
}

/// `document.shown` for one part's text.
fn shown(text: &str) -> String {
    let numbers = source_numbers(text);
    let found = references::parse(text);
    let mut every: Vec<&RefSpan> = found.refs.iter().collect();
    every.sort_by_key(|r| r.start);
    let mut text = text.to_owned();
    if let Some(line) = sources_line(&text).map(str::to_owned)
        && !numbers.is_empty()
    {
        let mut numbered = String::new();
        let mut pos = 0;
        for (start, end, target) in links(&line) {
            numbered.push_str(&line[pos..start]);
            if let Some(n) = numbers.get(&note_key(target)) {
                numbered.push_str(&["[", &n.to_string(), "] "].concat());
            }
            numbered.push_str(&line[start..end]);
            pos = end;
        }
        numbered.push_str(&line[pos..]);
        let at = text.rfind(&line).unwrap_or(0);
        text.replace_range(at..at + line.len(), &numbered);
    }
    let mut out = String::new();
    let mut pos = 0;
    for r in every {
        let label = &text[r.start + 1..r.label_end];
        let seen = match numbers.get(&note_key(&text[r.label_end + 2..r.end - 1])) {
            None => format!("[{}]", if label.is_empty() { "note" } else { label }),
            Some(n) if r.trailing => format!("[{n}]"),
            Some(n) => py::strip(&format!("{label} [{n}]")).to_owned(),
        };
        out.push_str(&text[pos..r.start]);
        out.push_str(&seen);
        pos = r.end;
    }
    out + &text[pos..]
}

/// `document.shown_file`: `shown` for each part of a whole synthesis file; the frontmatter and the headings stay as
/// stored.
#[must_use]
pub(in crate::notes) fn shown_file(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let first =
        frontmatter::split(text).map_or(0, |parts| text[..parts.end()].matches('\n').count());
    let heads = headings(&lines, first);
    let mut out: Vec<String> = lines[..first].iter().map(|l| (*l).to_owned()).collect();
    let bounds = std::iter::once(first).chain(heads.iter().map(|(i, _)| i + 1));
    let ends = heads.iter().map(|(i, _)| *i).chain([lines.len()]);
    for (n, (start, end)) in bounds.zip(ends).enumerate() {
        if start < end {
            out.extend(
                shown(&lines[start..end].join("\n"))
                    .split('\n')
                    .map(str::to_owned),
            );
        }
        if let Some((at, _)) = heads.get(n) {
            out.push(lines[*at].to_owned());
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::normpath;

    /// Expected values are `posixpath.normpath` of Python 3.12.
    #[test]
    fn normpath_is_posixpaths() {
        for (path, want) in [
            ("//a", "//a"),
            ("///a", "/a"),
            ("a/./b", "a/b"),
            ("/..", "/"),
            ("/../a", "/a"),
            ("//..", "//"),
            ("../a", "../a"),
            ("a/../..", ".."),
            ("a//b/", "a/b"),
            ("/a/..", "/"),
            (".", "."),
            ("", "."),
        ] {
            assert_eq!(normpath(path), want, "{path:?}");
        }
    }
}
