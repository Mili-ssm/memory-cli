//! What `mem synthesis split` asks of the two parts a part is cut into (`syntheses/split_conservation.py`
//! `check_conservation`, `commands/split_plan.py` `_link` and the check that the child's sources support every
//! moved note), for parts this port judges as Python does (`verdict::judged`, no control character but `\n` and
//! `\t`). Any other part gives `None`, which the command refuses.

use super::change::resolved;
use super::references::{self, is_ref};
use super::section::sources_line;
use super::sources::{is_relative, links};
use super::units::without_references;
use crate::files;
use crate::py;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const FOLDER: &str = "syntheses";

/// `_references`: the files the references of the body and the notes on the `Sources:` line name.
fn references_of(base: &Path, text: &str) -> Option<HashSet<PathBuf>> {
    let found = references::parse(text);
    let mut files = HashSet::new();
    for r in &found.refs {
        files.insert(resolved(base, &text[r.label_end + 2..r.end - 1])?);
    }
    for (_, target) in links(sources_line(text).unwrap_or("")) {
        if is_relative(target) && is_ref(target) {
            files.insert(resolved(base, target)?);
        }
    }
    Some(files)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn digits_end(bytes: &[u8], from: usize) -> usize {
    from + bytes[from..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count()
}

/// `%?(?!\w)` at `at`, greedy with the backtrack to no `%`.
fn percent(bytes: &[u8], at: usize) -> Option<usize> {
    let ahead = |i: usize| bytes.get(i).is_none_or(|&b| !is_word(b));
    if bytes.get(at) == Some(&b'%') && ahead(at + 1) {
        return Some(at + 1);
    }
    ahead(at).then_some(at)
}

/// `(?:[.,]\d+)*` then `%?(?!\w)` from `at`, as the regex backtracks.
fn groups(bytes: &[u8], at: usize) -> Option<usize> {
    if matches!(bytes.get(at), Some(b'.' | b',')) {
        let run = digits_end(bytes, at + 1);
        for end in ((at + 2)..=run).rev() {
            if let Some(found) = groups(bytes, end) {
                return Some(found);
            }
        }
    }
    percent(bytes, at)
}

/// `_FIGURE.findall`: `(?<![\w.])[+-]?\d+(?:[.,]\d+)*%?(?!\w)` (ASCII digits).
fn find_figures(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let clear = text.get(..at).is_some_and(|before| {
            before
                .chars()
                .next_back()
                .is_none_or(|c| !(crate::py::chars::is_word(c) || c == '.'))
        });
        let digits = at + usize::from(matches!(bytes[at], b'+' | b'-'));
        let end = (clear && bytes.get(digits).is_some_and(u8::is_ascii_digit))
            .then(|| {
                ((digits + 1)..=digits_end(bytes, digits))
                    .rev()
                    .find_map(|stop| groups(bytes, stop))
            })
            .flatten();
        match end {
            Some(end) => {
                found.push(&text[at..end]);
                at = end;
            }
            None => at += 1,
        }
    }
    found
}

/// `https?://[^\s<>]+` removed from a line.
fn without_urls(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &line[at..];
        let start = ["https://", "http://"]
            .iter()
            .find(|p| rest.starts_with(**p))
            .map(|p| p.len());
        let end = start.map(|n| {
            at + n
                + bytes[at + n..]
                    .iter()
                    .take_while(|b| !matches!(**b, b' ' | b'\t' | b'\n' | b'<' | b'>'))
                    .count()
        });
        match (start, end) {
            (Some(n), Some(end)) if end > at + n => at = end,
            _ => {
                let next = rest.chars().next().map_or(1, char::len_utf8);
                out.push_str(&rest[..next]);
                at += next;
            }
        }
    }
    out
}

/// `_figures`: how often each figure appears in the body, links reduced to their labels, URLs dropped.
fn figures(text: &str) -> HashMap<String, usize> {
    let found = references::parse(text);
    let body = without_references(text, (0, found.body_end), found.refs.iter().collect());
    let lines: Vec<String> = body
        .split('\n')
        .map(|line| {
            let mut plain = String::new();
            let mut pos = 0;
            for (range, target) in links(line) {
                plain.push_str(&line[pos..range.start]);
                plain.push_str(&line[range.start + 1..range.end - target.len() - 3]);
                pos = range.end;
            }
            plain.push_str(&line[pos..]);
            without_urls(&plain)
        })
        .collect();
    let mut count = HashMap::new();
    for figure in find_figures(&lines.join("\n")) {
        *count.entry(figure.to_owned()).or_insert(0) += 1;
    }
    count
}

/// `check_conservation`: one line per note the original names and neither part does, then one per figure of it that
/// is missing, as often as it is. `None` for a link this port cannot resolve.
pub(in crate::notes) fn missing(
    root: &Path,
    original: &str,
    (retained, moved): (&str, &str),
) -> Option<Vec<String>> {
    let base = root.join(FOLDER);
    let mut kept = references_of(&base, retained)?;
    kept.extend(references_of(&base, moved)?);
    let named = references_of(&base, original)?;
    let lost: BTreeSet<&PathBuf> = named.difference(&kept).collect();
    let mut problems: Vec<String> = lost
        .iter()
        .map(|path| format!("missing reference: {}", path.display()))
        .collect();
    let (kept_figures, moved_figures) = (figures(retained), figures(moved));
    for (figure, n) in figures(original).into_iter().collect::<BTreeMap<_, _>>() {
        let left =
            kept_figures.get(&figure).unwrap_or(&0) + moved_figures.get(&figure).unwrap_or(&0);
        let lines = (left..n).map(|_| format!("missing figure: {figure}"));
        problems.extend(lines);
    }
    Some(problems)
}

/// Every note in `notes` (paths from the store) is on the `Sources:` line of `child`. `None` for a link this port
/// does not resolve as Python does.
pub(in crate::notes) fn supports(root: &Path, child: &str, notes: &[String]) -> Option<bool> {
    let base = root.join(FOLDER);
    let mut sources = HashSet::new();
    for (_, target) in links(sources_line(child).unwrap_or("")) {
        sources.insert(resolved(&base, target)?);
    }
    Some(
        notes
            .iter()
            .all(|rel| sources.contains(&files::resolve(&root.join(rel)))),
    )
}

/// `split_plan._link`: the text with `See also: [label](target)` before its `Sources:` line, else at its end.
pub(in crate::notes) fn with_see_also(text: &str, label: &str, target: &str) -> String {
    let link = format!("See also: [{label}]({target})");
    match sources_line(text).and_then(|line| text.rfind(line)) {
        Some(index) => format!(
            "{}\n\n{link}\n\n{}",
            text[..index].trim_end_matches(py::is_space),
            &text[index..]
        ),
        None => format!("{}\n\n{link}", text.trim_end_matches(py::is_space)),
    }
}

#[cfg(test)]
mod tests;
