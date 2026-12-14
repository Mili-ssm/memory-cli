//! `mem stats` (`commands/read.py` `cmd_stats`): the counts of a store, and the notes no other file links to
//! (`notes/links.py` `orphan_notes`). Read only; a case this port does not read as Python does is [`Stop::Unsupported`].

use super::check::links::{markdown_files, text_is_judged};
use super::check::scope;
use super::discover::{discover_notes, read_text};
use super::search::links::relative_links;
use super::synthesis::Library;
use super::topics::{Topics, TopicsError, TopicsFailure};
use super::{Note, Stop};
use crate::files;
use crate::platform::files::normpath;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// `INDEX_FOLDERS`: the folders of typed notes, in the order `mem stats` lists them.
pub const KINDS: [&str; 3] = ["literature", "knowledge", "research"];

/// The notes of one domain folder of `literature` or `knowledge`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Domain {
    pub kind: &'static str,
    pub name: String,
    pub notes: usize,
}

/// The counts `mem stats` prints for a store, in the order it prints them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The notes of each of [`KINDS`].
    pub kinds: [usize; 3],
    /// Per kind (`literature`, then `knowledge`), the domains by name.
    pub domains: Vec<Domain>,
    /// The syntheses and their parts, `None` when the store holds no synthesis.
    pub syntheses: Option<(usize, usize)>,
    pub orphans: usize,
    pub topics: usize,
    /// The characters of every note text (code points, not bytes).
    pub chars: usize,
}

/// The counts of the store at `root`.
///
/// # Errors
/// [`Stop::Unsupported`] for a store this port does not read as Python does (a synthesis that does not load
/// cleanly, a topics file Python words an error for, a link or a name it reads differently).
pub fn summarize(root: &Path) -> Result<Summary, Stop> {
    let notes = discover_notes(root);
    let topics = match Topics::load_worded(root) {
        Ok(topics) => topics.ids().collect::<HashSet<_>>().len(),
        // `_stats_topic_count`: a `FrontmatterError` counts none
        Err(TopicsFailure {
            error: TopicsError::Message(_),
            ..
        }) => 0,
        Err(TopicsFailure {
            error: TopicsError::Unsupported,
            ..
        }) => return Err(Stop::Unsupported),
    };
    Ok(Summary {
        kinds: KINDS.map(|kind| notes.iter().filter(|n| n.kind == kind).count()),
        domains: domains(&notes),
        syntheses: synthesis_counts(root)?,
        orphans: orphans_among(root, &notes)?.len(),
        topics,
        chars: notes.iter().map(|n| n.text.chars().count()).sum(),
    })
}

/// The syntheses and their parts, `None` when there is none (`_stats_note_lines` lists the line only then).
fn synthesis_counts(root: &Path) -> Result<Option<(usize, usize)>, Stop> {
    let (syntheses, parts) = Library::load(root)?.counts();
    Ok((syntheses > 0).then_some((syntheses, parts)))
}

/// The notes per domain folder of `literature` and `knowledge`, domains sorted by code points.
fn domains(notes: &[Note]) -> Vec<Domain> {
    let mut found = Vec::new();
    for kind in ["literature", "knowledge"] {
        let mut counts: BTreeMap<Vec<u32>, (String, usize)> = BTreeMap::new();
        for note in notes.iter().filter(|n| n.kind == kind) {
            let name = note.rel.split('/').nth(1).unwrap_or_default();
            counts
                .entry(files::code_points(name).collect())
                .or_insert_with(|| (name.to_owned(), 0))
                .1 += 1;
        }
        found.extend(counts.into_values().map(|(name, notes)| Domain {
            kind: if kind == "literature" {
                KINDS[0]
            } else {
                KINDS[1]
            },
            name,
            notes,
        }));
    }
    found
}

/// `mem stats --orphans [PATH...]`: the orphan notes inside the paths (all of them without a path), sorted.
///
/// # Errors
/// [`Stop::Message`] with Python's text for a path that is not in the hub; [`Stop::Unsupported`] as [`summarize`].
pub fn orphans_in(root: &Path, paths: &[String]) -> Result<Vec<String>, Stop> {
    let scopes = scope::resolve(root, paths)?;
    let mut found = orphans_among(root, &discover_notes(root))?;
    found.retain(|rel| scope::contains(&scopes, rel));
    Ok(found)
}

/// `orphan_notes`: the typed notes no other Markdown file links to, not counting the generated index READMEs.
fn orphans_among(root: &Path, notes: &[Note]) -> Result<Vec<String>, Stop> {
    // `os.path.normpath` keeps a leading `//`, which a path compare would not tell from `/`
    if root.to_str().is_none_or(|text| text.starts_with("//")) {
        return Err(Stop::Unsupported);
    }
    let mut linked: HashSet<PathBuf> = HashSet::new();
    for path in markdown_files(root)? {
        let rel = rel_text(root, &path)?;
        if is_index_readme(&rel) {
            continue;
        }
        let Ok(text) = read_text(&path) else {
            continue;
        };
        if !text_is_judged(&text) {
            return Err(Stop::Unsupported);
        }
        let own = normpath(&path);
        let folder = path.parent().unwrap_or(root);
        for link in relative_links(&text, false) {
            let mut target = normpath(&folder.join(&link.file_part));
            if is_folder(&target, &link.file_part)? {
                target.push("README.md");
            }
            if target != own {
                linked.insert(target);
            }
        }
    }
    let mut found = Vec::new();
    for note in notes {
        let own = normpath(&root.join(&note.rel));
        if !linked.contains(&own) {
            found.push(note.rel.clone());
        }
    }
    found.sort_by(|a, b| files::code_points(a).cmp(files::code_points(b)));
    Ok(found)
}

/// `Path(target).is_dir()`: a NUL makes it false; a `stat` failure other than a missing path raises in Python 3.12.
fn is_folder(target: &Path, file_part: &str) -> Result<bool, Stop> {
    if file_part.contains('\0') {
        return Ok(false);
    }
    match std::fs::metadata(target) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(Stop::Unsupported),
    }
}

/// The path from the store with `/`, as `as_posix()` writes it.
fn rel_text(root: &Path, path: &Path) -> Result<String, Stop> {
    let rel = path.strip_prefix(root).map_err(|_| Stop::Unsupported)?;
    rel.components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("/"))
        .ok_or(Stop::Unsupported)
}

/// `_is_index_readme`: `<folder>/README.md` of a typed folder, and `<literature|knowledge>/<domain>/README.md`.
pub(super) fn is_index_readme(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.last() == Some(&"README.md")
        && match parts.as_slice() {
            [folder, _] => KINDS.contains(folder),
            [folder, _, _] => ["literature", "knowledge"].contains(folder),
            _ => false,
        }
}

#[cfg(test)]
mod tests;
