//! Finding the typed notes below a root and reading each one.

use super::Note;
use crate::files;
use crate::frontmatter;
use crate::parallel;
use crate::yaml::{self, Profile, Value};
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub(super) use crate::files::body::{NOT_UTF8, normalized, read_text};

const BOM: char = '\u{feff}';

/// `split_frontmatter` on a text as stored (read by `read_bytes().decode`, not through `_read_text`): the BOM and
/// each CRLF go and a lone CR stays, so a file whose first line ends in a lone CR has no frontmatter. `None` when a
/// lone CR sits inside the block: libyaml reads it as a line break and this port's YAML reader is not proven to.
pub(super) fn split_stored(text: &str) -> Option<Split> {
    let plain = text.strip_prefix(BOM).unwrap_or(text).replace("\r\n", "\n");
    match split(&plain) {
        Ok(_) if frontmatter::split(&plain).is_some_and(|parts| parts.head().contains('\r')) => {
            None
        }
        found => Some(found),
    }
}

/// The start of the error text of a YAML failure whose wording is this port's own, not PyYAML's: Python prints other
/// words, so the commands that print it leave the call to Python.
const UNWORDED: &str = "invalid YAML in frontmatter (wording not PyYAML's)";

/// Whether `error` (the error text of a [`Note`]) is a YAML failure this port cannot word as Python does.
pub(super) fn is_unworded(error: &str) -> bool {
    error.starts_with(UNWORDED)
}

/// `_yaml_problem`: the `problem` PyYAML reports for the `text` that [`yaml::load`] refused with `error`, and the
/// 0-based line of the problem when it has one. A duplicate key is the one failure that is not libyaml's (the Hub
/// loader's own `ConstructorError`: the whole text composed first); `None` where the words are not certain.
pub(super) fn worded(text: &str, error: &yaml::Error) -> Option<(String, Option<usize>)> {
    if error.to_string().starts_with("found duplicate key ") {
        return Some((error.to_string(), error.line()));
    }
    let (problem, line) = yaml::pyyaml_problem(text)?;
    Some((problem.to_owned(), Some(line)))
}

/// What `split_frontmatter` gives: the data, the body and its first line, or the error and its line.
pub(super) type Split = Result<(Value, String, usize), (String, usize)>;

/// `split_frontmatter` on normalized text.
pub(super) fn split(text: &str) -> Split {
    if !text.starts_with("---\n") {
        return Err((
            "missing frontmatter block (file must start with '---')".into(),
            1,
        ));
    }
    let parts = frontmatter::split(text)
        .ok_or_else(|| ("frontmatter block is not closed with '---'".to_owned(), 1))?;
    // The block's first line is line 2 of the file; an error without a position reads as that line.
    let head = parts.head();
    let data = yaml::load(&head, Profile::Hub).map_err(|e| match worded(&head, &e) {
        Some((problem, line)) => (
            format!("invalid YAML in frontmatter: {problem}"),
            line.map_or(2, |line| line + 2),
        ),
        None => (
            format!("{UNWORDED}: {e}"),
            e.line().map_or(2, |line| line + 2),
        ),
    })?;
    Ok((data, parts.body.to_owned(), parts.body_line()))
}

pub(super) fn read_note(kind: &'static str, path: &Path, rel: String) -> Note {
    #[cfg(test)]
    crate::files::parsed::note(path);
    note_from(kind, rel, read_text(path))
}

/// A note as [`read_note`] builds it from the result of reading its text.
fn note_from(kind: &'static str, rel: String, read: Result<String, String>) -> Note {
    let failed = |error: String, body: String, text: String, error_line: usize| Note {
        kind,
        rel: rel.clone(),
        meta: Value::Null,
        body,
        body_line: 1,
        text,
        error: Some(error),
        error_line,
    };
    let text = match read {
        Ok(text) => text,
        Err(error) => return failed(error, String::new(), String::new(), 1),
    };
    match split(&text) {
        Ok((meta, body, body_line)) => Note {
            kind,
            rel,
            meta,
            body,
            body_line,
            text,
            error: None,
            error_line: 1,
        },
        Err((error, line)) => failed(error, text.clone(), text, line),
    }
}

/// `(kind, path, rel)` of what the note globs match, before Python's `is_file` and hidden checks.
fn candidates(root: &Path) -> Vec<(&'static str, PathBuf, String)> {
    walk(root).0
}

/// Why the notes below `root` cannot all be seen: the first folder that exists and cannot be listed. A command that
/// writes refuses then, because a note it does not see is one it would not keep in step.
#[must_use]
pub fn unlisted_folder(root: &Path) -> Option<String> {
    walk(root)
        .1
        .map(|(folder, error)| files::io_error(&folder, &error).message)
}

type Candidates = Vec<(&'static str, PathBuf, String)>;

/// The candidates, and the first folder that could not be listed.
fn walk(root: &Path) -> (Candidates, Option<(PathBuf, std::io::Error)>) {
    let mut found = Vec::new();
    let mut unlisted = None;
    for kind in ["literature", "knowledge", "research"] {
        let kind_dir = root.join(kind);
        let folders = files::subfolders(&kind_dir).unwrap_or_else(|error| {
            unlisted.get_or_insert((kind_dir, error));
            Vec::new()
        });
        for (folder, dir) in folders {
            let suffix = if kind == "research" {
                "README.md"
            } else {
                ".md"
            };
            let matches = files::glob_suffix(&dir, suffix).unwrap_or_else(|error| {
                unlisted.get_or_insert((dir.clone(), error));
                Vec::new()
            });
            for (name, path) in matches {
                if files::is_named(&name, "README.md") == (kind == "research") {
                    found.push((kind, path, format!("{kind}/{folder}/{name}")));
                }
            }
        }
    }
    (found, unlisted)
}

/// `(kind, path, rel)` of the typed notes: `literature/*/*.md` and `knowledge/*/*.md` (not `README.md`),
/// `research/*/README.md`; regular files, no hidden component.
pub(super) fn note_files(root: &Path) -> Vec<(&'static str, PathBuf, String)> {
    candidates(root)
        .into_iter()
        .filter(|(_, path, rel)| {
            let hidden = rel.split('/').skip(1).any(|part| part.starts_with('.'));
            !hidden && files::is_file(path)
        })
        .collect()
}

/// Whether Python's `is_file` on a note candidate raises (see [`files::stat_raises`]).
pub(super) fn stat_raises(root: &Path) -> bool {
    candidates(root)
        .iter()
        .any(|(_, path, _)| files::stat_raises(path))
}

/// A file's text in memory instead of on disk: `None` is a file that is gone (`rel` is relative to the root).
pub(super) type Overlay<'a> = &'a [(String, Option<String>)];

/// The kind of note a store-relative path names, if it is one (the globs of [`candidates`], no hidden component).
fn note_kind(rel: &str) -> Option<&'static str> {
    let parts: Vec<&str> = rel.split('/').collect();
    let [kind, _, name] = parts[..] else {
        return None;
    };
    if parts.iter().skip(1).any(|part| part.starts_with('.')) {
        return None;
    }
    match kind {
        "research" if files::is_named(name, "README.md") => Some("research"),
        "literature" | "knowledge"
            if name
                .get(name.len().saturating_sub(3)..)
                .is_some_and(|tail| files::is_named(tail, ".md"))
                && !files::is_named(name, "README.md") =>
        {
            Some(if kind == "literature" {
                "literature"
            } else {
                "knowledge"
            })
        }
        _ => None,
    }
}

/// [`discover_notes`] as the store would be once `overlay` is written.
pub(super) fn discover_notes_over(root: &Path, overlay: Overlay) -> Vec<Note> {
    let replaced = |rel: &str| overlay.iter().find(|(r, _)| r == rel).map(|(_, t)| t);
    let found = parallel::map(&note_files(root), |(kind, path, rel)| match replaced(rel) {
        None => Some(read_note(kind, path, rel.clone())),
        Some(None) => None,
        Some(Some(text)) => Some(note_from(kind, rel.clone(), Ok(normalized(text)))),
    });
    let mut notes: Vec<Note> = found.into_iter().flatten().collect();
    for (rel, text) in overlay {
        let Some((kind, text)) = note_kind(rel).zip(text.as_ref()) else {
            continue;
        };
        if !notes.iter().any(|n| n.rel == *rel) {
            notes.push(note_from(kind, rel.clone(), Ok(normalized(text))));
        }
    }
    notes.sort_by(|a, b| files::code_points(&a.rel).cmp(files::code_points(&b.rel)));
    notes
}

/// The typed notes below `root`, sorted by path.
#[must_use]
pub fn discover_notes(root: &Path) -> Vec<Note> {
    let mut notes = parallel::map(&note_files(root), |(kind, path, rel)| {
        read_note(kind, path, rel.clone())
    });
    notes.sort_by(|a, b| files::code_points(&a.rel).cmp(files::code_points(&b.rel)));
    notes
}

fn string(out: &mut String, text: &str) {
    out.push_str(&serde_json::to_string(text).expect("a string serializes"));
}

/// The canonical JSON the differential tests compare: an array of objects with the value in `yaml::to_json` form.
#[must_use]
pub fn to_json(notes: &[Note]) -> String {
    let mut out = String::from("[");
    for (i, note) in notes.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"type\":");
        string(&mut out, note.kind);
        out.push_str(",\"rel\":");
        string(&mut out, &note.rel);
        let _ = write!(out, ",\"meta\":{}", yaml::to_json(&note.meta));
        out.push_str(",\"body\":");
        string(&mut out, &note.body);
        let _ = write!(out, ",\"body_line\":{}", note.body_line);
        out.push_str(",\"text\":");
        string(&mut out, &note.text);
        out.push_str(",\"error\":");
        match &note.error {
            Some(error) => string(&mut out, error),
            None => out.push_str("null"),
        }
        let _ = write!(out, ",\"error_line\":{}}}", note.error_line);
    }
    out.push(']');
    files::escape_json(&out)
}

#[cfg(test)]
mod tests {
    use super::{normalized, split};

    #[test]
    fn text_mode_turns_every_cr_into_lf_and_drops_the_bom() {
        assert_eq!(normalized("\u{feff}a\r\nb\rc\n"), "a\nb\nc\n");
    }

    #[test]
    fn a_text_without_a_block_or_with_an_unclosed_one_is_an_error() {
        assert!(split("a: 1\n").is_err());
        assert!(split("---\na: 1\n").is_err());
        assert!(split("---\na: 1\n---\nbody\n").is_ok());
    }
}
