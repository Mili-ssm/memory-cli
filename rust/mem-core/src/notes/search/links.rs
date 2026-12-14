//! The hub-relative paths a note links to (`search._link_targets` over `links._relative_links` with reference
//! definitions): links in fenced blocks and code spans do not count; a folder link means its `README.md`.
//!
//! Paths are resolved lexically against the note's folder, as Python does with the absolute root, so a link that
//! leaves the root and re-enters it counts; a target that ends outside the root, or an absolute one, names no note
//! of the corpus, so it is left out.

use super::super::Note;
use super::super::meta::in_fence;
use crate::platform::files::relpath;
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::sync::LazyLock;

/// Python's `\s` (Unicode white space and the ASCII separators U+001C to U+001F), spelled out for a character
/// class because the regex crate is built without its Unicode tables.
macro_rules! space {
    () => {
        r"\t\n\x0b\x0c\r \x1c-\x1f\x{85}\x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}"
    };
}

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\[[^\]]*\]\([",
        space!(),
        r"]*(?:<([^<>\n]*)>|((?:[^()",
        space!(),
        r"]|\([^()",
        space!(),
        r"]*\))+))(?:[",
        space!(),
        r#"]+(?:"[^"]*"|'[^']*'|\([^)]*\)))?["#,
        space!(),
        r"]*\)"
    ))
    .expect("the link pattern is valid")
});

static REFDEF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"^ {0,3}\[[^\]]+\]:[ \t]*(?:<([^<>\n]*)>|([^"#,
        space!(),
        r#"]+))(?:[ \t]+(?:"[^"]*"|'[^']*'|\([^)]*\)))?[ \t]*$"#
    ))
    .expect("the reference pattern is valid")
});

static SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-zA-Z][a-zA-Z0-9+.\-]*:").expect("the scheme pattern is valid")
});

/// `text` without its inline links, label included (`_LINK.sub("", text)`).
pub(in crate::notes) fn without_links(text: &str) -> String {
    LINK.replace_all(text, "").into_owned()
}

/// `_blank`-ing of code: the fenced lines emptied and the inline code spans replaced by their newlines.
fn strip_code(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let kept: Vec<&str> = lines
        .iter()
        .zip(in_fence(&lines))
        .map(|(line, fenced)| if fenced { "" } else { *line })
        .collect();
    blank_code_spans(&kept.join("\n"))
}

/// The text with each fenced line and each code span replaced by spaces (`_link_edits`' mask): every other character
/// keeps its line and its column.
pub(in crate::notes) fn mask_code(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let kept: Vec<String> = lines
        .iter()
        .zip(in_fence(&lines))
        .map(|(line, fenced)| {
            if fenced {
                " ".repeat(line.chars().count())
            } else {
                (*line).to_owned()
            }
        })
        .collect();
    mask_code_spans(&kept.join("\n"))
}

/// Whether a blank line (a newline, spaces or tabs, a newline) starts at `at`.
fn blank_line_at(bytes: &[u8], at: usize) -> bool {
    bytes[at] == b'\n'
        && bytes[at + 1..]
            .iter()
            .position(|b| !matches!(b, b' ' | b'\t'))
            .is_some_and(|skip| bytes[at + 1 + skip] == b'\n')
}

/// `_CODE_SPAN.sub(_blank, text)`: a run of `n` backticks, text with no blank line, and the next run of exactly
/// `n` backticks; the span's characters become its newlines. A run that closes nothing is skipped whole.
pub(super) fn blank_code_spans(text: &str) -> String {
    replace_code_spans(text, |span| "\n".repeat(span.matches('\n').count()))
}

/// `_CODE_SPAN.sub(lambda m: re.sub(r"[^\n]", " ", m.group(0)), text)`: each span's characters become spaces, its
/// newlines stay, so every other character keeps its place in its line.
fn mask_code_spans(text: &str) -> String {
    replace_code_spans(text, |span| {
        span.chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect()
    })
}

/// `_CODE_SPAN.sub(blank, text)` with the replacement of a span given.
fn replace_code_spans(text: &str, blank: impl Fn(&str) -> String) -> String {
    let bytes = text.as_bytes();
    let run_end = |from: usize| from + bytes[from..].iter().take_while(|b| **b == b'`').count();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let open_end = run_end(at);
        let width = open_end - at;
        let mut close = None;
        let mut probe = open_end;
        while probe < bytes.len() && !blank_line_at(bytes, probe) {
            if bytes[probe] == b'`' {
                let end = run_end(probe);
                if probe > open_end && end - probe == width {
                    close = Some(end);
                    break;
                }
                probe = end;
            } else {
                probe += 1;
            }
        }
        if let Some(end) = close {
            out.push_str(&text[copied..at]);
            out.push_str(&blank(&text[at..end]));
            copied = end;
            at = end;
        } else {
            at = open_end;
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// `urllib.parse.unquote`: `%XX` escapes decoded as UTF-8, invalid bytes replaced.
pub(in crate::notes) fn unquote(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut raw = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            raw.push(u8::try_from(high * 16 + low).unwrap_or(0));
            at += 3;
        } else {
            raw.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

/// `_target_spans`: the byte span of the target of each inline link in `line`, and of its reference definition
/// when `refs`.
pub(in crate::notes) fn target_spans(line: &str, refs: bool) -> Vec<(usize, usize)> {
    let span = |c: regex::Captures| c.get(1).or_else(|| c.get(2)).map(|m| (m.start(), m.end()));
    let mut spans: Vec<(usize, usize)> = LINK.captures_iter(line).filter_map(span).collect();
    if refs && let Some(c) = REFDEF.captures(line) {
        spans.extend(span(c));
    }
    spans
}

/// Whether a link target is no relative file: an anchor, a `mailto:` or one with a scheme.
pub(in crate::notes) fn is_external(target: &str) -> bool {
    target.starts_with(['#']) || target.starts_with("mailto:") || SCHEME.is_match(target)
}

/// A relative link outside code: its line, its target as written and the decoded file part of the target.
pub(in crate::notes) struct Link {
    pub line: usize,
    pub target: String,
    pub file_part: String,
}

/// `_relative_links`: each relative link of `text` outside code; anchors and URLs are skipped. Reference
/// definitions count as links only with `refs` (`check` keeps its own scan).
pub(in crate::notes) fn relative_links(text: &str, refs: bool) -> Vec<Link> {
    let mut found = Vec::new();
    for (index, line) in strip_code(text).split('\n').enumerate() {
        for (start, end) in target_spans(line, refs) {
            let target = &line[start..end];
            if is_external(target) {
                continue;
            }
            let file_part = unquote(target.split('#').next().unwrap_or(""));
            if !file_part.is_empty() {
                found.push(Link {
                    line: index + 1,
                    target: target.to_owned(),
                    file_part,
                });
            }
        }
    }
    found
}

/// The file parts of the relative links of `text` outside code, reference definitions included, in order.
pub(super) fn file_parts(text: &str) -> Vec<String> {
    relative_links(text, true)
        .into_iter()
        .map(|link| link.file_part)
        .collect()
}

/// Hub-relative paths `note` links to (a folder link means its `README.md`).
#[must_use]
pub fn link_targets(root: &Path, note: &Note) -> BTreeSet<String> {
    targets_of(root, note).0
}

/// [`link_targets`] when it holds every target Python's `_link_targets` finds; `None` when a link is left out (an
/// absolute path, a NUL, a target outside the store or one that is not text), which Python lists.
#[must_use]
pub(in crate::notes) fn exact_link_targets(root: &Path, note: &Note) -> Option<BTreeSet<String>> {
    let (targets, left_out) = targets_of(root, note);
    (!left_out).then_some(targets)
}

/// The targets, and whether a link was left out of them.
fn targets_of(root: &Path, note: &Note) -> (BTreeSet<String>, bool) {
    let folder = note.rel.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut targets = BTreeSet::new();
    let mut left_out = false;
    for part in file_parts(&note.body) {
        if part.starts_with('/') || part.contains('\0') {
            left_out = true;
            continue;
        }
        let Ok(rel) = relpath(&root.join(folder).join(&part), root) else {
            left_out = true;
            continue;
        };
        if rel.components().next() == Some(Component::ParentDir) {
            left_out = true;
            continue;
        }
        // `/` on every OS, as Python's `as_posix()`: Windows' `relpath` joins with `\`.
        let Some(parts) = rel
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
        else {
            left_out = true;
            continue;
        };
        let rel = if parts.is_empty() {
            ".".to_owned()
        } else {
            parts.join("/")
        };
        let is_folder = rel == "." || root.join(&rel).is_dir();
        targets.insert(match (is_folder, rel.as_str()) {
            (true, ".") => "README.md".to_owned(),
            (true, _) => format!("{rel}/README.md"),
            _ => rel,
        });
    }
    (targets, left_out)
}
