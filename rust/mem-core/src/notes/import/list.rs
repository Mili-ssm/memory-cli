//! The files an import lists (`sources._import_files`): the three note folders, and `.sources` on request, walked
//! top-down as `os.walk` does, never through a link and never into a hidden or cache folder.

use crate::platform::safe_io::refuse_symlink_chain;
use std::fs;
use std::path::Path;

const FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];
/// What an investigation's documents are made of: the text and the figures it embeds.
const DOCUMENTS: [&str; 7] = [".md", ".png", ".jpg", ".jpeg", ".svg", ".gif", ".webp"];
const SOURCES: &str = ".sources";

/// Which files to list.
pub(super) struct Options {
    pub with_sources: bool,
    pub research_data: bool,
}

/// `Path(name).suffix`.
fn suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// `_import_keeps`: not a hidden file (but under `.sources`), not an investigation's data or code unless asked, not
/// a generated listing (`folder/README.md` and, for literature and knowledge, `folder/topic/README.md`).
fn keeps(rel: &str, top: &str, research_data: bool) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let name = parts.last().copied().unwrap_or("");
    if top != SOURCES && name.starts_with('.') {
        return false;
    }
    if top == "research"
        && !research_data
        && !DOCUMENTS.contains(&suffix(name).to_lowercase().as_str())
    {
        return false;
    }
    let listing_depth = if top == "research" {
        parts.len() == 2
    } else {
        parts.len() == 2 || parts.len() == 3
    };
    !(name == "README.md" && top != SOURCES && listing_depth)
}

/// `_import_refused`: whether the path is a link or under one; its source-relative path then goes to `skipped`.
fn refused(src: &Path, rel: &str, skipped: &mut Vec<String>) -> bool {
    if refuse_symlink_chain(src, &src.join(rel)).is_err() {
        skipped.push(rel.to_owned());
        return true;
    }
    false
}

fn join(here: &str, name: &str) -> String {
    format!("{here}/{name}")
}

/// One folder of the walk: its files that are kept, then its sub-folders in sorted order.
fn walk(
    (src, top, options): (&Path, &str, &Options),
    here: &str,
    out: &mut (Vec<String>, &mut Vec<String>),
) -> Result<(), String> {
    // `os.walk` ignores a folder it cannot read
    let Ok(entries) = fs::read_dir(src.join(here)) else {
        return Ok(());
    };
    let (mut dirs, mut names) = (Vec::new(), Vec::new());
    for entry in entries.flatten() {
        let name = entry.file_name().into_string().map_err(|name| {
            format!(
                "a source name that is not UTF-8 in {here}: {}; rename it",
                name.to_string_lossy()
            )
        })?;
        if fs::metadata(entry.path()).is_ok_and(|meta| meta.is_dir()) {
            dirs.push(name);
        } else {
            names.push(name);
        }
    }
    dirs.sort();
    let descend: Vec<String> = dirs
        .into_iter()
        .filter(|dir| top == SOURCES || !dir.starts_with('.'))
        .filter(|dir| dir != "__pycache__" && !refused(src, &join(here, dir), out.1))
        .collect();
    for name in names {
        let rel = join(here, &name);
        if refused(src, &rel, out.1) || !keeps(&rel, top, options.research_data) {
            continue;
        }
        if !fs::symlink_metadata(src.join(&rel)).is_ok_and(|meta| meta.is_file()) {
            return Err(format!(
                "{rel} in the source is not a regular file; remove it"
            ));
        }
        out.0.push(rel);
    }
    for dir in descend {
        walk((src, top, options), &join(here, &dir), out)?;
    }
    Ok(())
}

/// The source-relative paths to import, sorted; a link, or anything under one, goes to `skipped` instead.
///
/// # Errors
/// The reason to refuse: a name that is not UTF-8, an entry that is no regular file.
pub(super) fn listed(
    src: &Path,
    options: &Options,
    skipped: &mut Vec<String>,
) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let tops = FOLDERS
        .iter()
        .copied()
        .chain(options.with_sources.then_some(SOURCES));
    for top in tops {
        if crate::files::is_link(&src.join(top)) {
            refused(src, top, skipped);
            continue;
        }
        let mut out = (Vec::new(), &mut *skipped);
        walk((src, top, options), top, &mut out)?;
        found.append(&mut out.0);
    }
    found.sort();
    Ok(found)
}

/// `_note_kind`: the kind of note a listed path is, when it is one.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "`endswith(\".md\")` is case-sensitive in Python"
)]
pub(super) fn note_kind(rel: &str) -> Option<&'static str> {
    let parts: Vec<&str> = rel.split('/').collect();
    let [top, _, name] = parts.as_slice() else {
        return None;
    };
    match *top {
        "literature" if name.ends_with(".md") && *name != "README.md" => Some("literature"),
        "knowledge" if name.ends_with(".md") && *name != "README.md" => Some("knowledge"),
        "research" if *name == "README.md" => Some("research"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{keeps, note_kind, suffix};

    #[test]
    fn the_generated_listings_and_the_data_of_an_investigation_are_not_kept() {
        assert!(!keeps("literature/README.md", "literature", false));
        assert!(!keeps("literature/ml/README.md", "literature", false));
        assert!(keeps("literature/ml/a/README.md", "literature", false));
        assert!(keeps("research/x/README.md", "research", false));
        assert!(!keeps("research/README.md", "research", false));
        assert!(!keeps("research/x/data.csv", "research", false));
        assert!(keeps("research/x/data.csv", "research", true));
        assert!(keeps("research/x/fig.PNG", "research", false));
        assert!(!keeps("knowledge/ml/.x.md", "knowledge", false));
        assert!(keeps(".sources/a/.x", ".sources", false));
    }

    #[test]
    fn a_suffix_is_pathlibs() {
        assert_eq!(suffix("a.md"), ".md");
        assert_eq!(suffix(".md"), "");
        assert_eq!(suffix("a."), "");
        assert_eq!(suffix("a.tar.gz"), ".gz");
    }

    #[test]
    fn a_note_is_three_parts_deep() {
        assert_eq!(note_kind("literature/ml/a.md"), Some("literature"));
        assert_eq!(note_kind("research/x/README.md"), Some("research"));
        assert_eq!(note_kind("research/x/a.md"), None);
        assert_eq!(note_kind("knowledge/ml/README.md"), None);
        assert_eq!(note_kind("knowledge/a.md"), None);
    }
}
