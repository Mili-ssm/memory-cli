//! What a source folder holds, read the way `sources.py` reads it: `_txt_files`, `_largest_copy`.

use crate::files;
use crate::memories::{Outcome, defer_unported};
use std::path::{Path, PathBuf};

/// The entries of a source folder (`folder.iterdir()`), listed once.
pub(super) struct Folder<'a> {
    path: &'a Path,
    entries: Vec<(String, PathBuf)>,
}

/// The PDF to convert: its file name and the folder it is in.
pub(super) struct Source<'a> {
    pub pdf: String,
    pub folder: &'a Path,
}

/// `Path.suffix` in lower case: the text from the last dot, empty for a name that starts with its only dot or
/// ends with one.
pub(super) fn suffix_lower(name: &str) -> String {
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => name[at..].to_lowercase(),
        _ => String::new(),
    }
}

impl<'a> Folder<'a> {
    /// # Errors
    /// The hand-over for a folder or an entry Python reports in its own words (an unreadable folder, a name that
    /// is not text).
    pub(super) fn read(path: &'a Path) -> Result<Self, Outcome> {
        let Ok(listing) = std::fs::read_dir(path) else {
            return defer_unported("a source folder Python cannot list");
        };
        let mut entries = Vec::new();
        for entry in listing {
            let Ok(entry) = entry else {
                return defer_unported("a source folder Python cannot list");
            };
            let Some(name) = files::name_text(&entry.file_name()) else {
                return defer_unported("a file name Python reads differently");
            };
            entries.push((name, entry.path()));
        }
        Ok(Self { path, entries })
    }

    /// Some entry is not a symlink (the folder counts as cached).
    pub(super) fn has_regular_entry(&self) -> bool {
        self.entries.iter().any(|(_, path)| !files::is_link(path))
    }

    /// `_txt_files`: some entry (any kind, any case) ends in `.txt`.
    pub(super) fn has_text(&self) -> bool {
        self.entries
            .iter()
            .any(|(name, _)| suffix_lower(name) == ".txt")
    }

    /// The regular files (no symlinks) matching `*<suffix>`, with their sizes.
    fn copies(&self, suffix: &str) -> Result<Vec<(String, u64)>, Outcome> {
        let mut found = Vec::new();
        let listed = files::glob_suffix(self.path, suffix)
            .or_else(|_| defer_unported("a source folder that cannot be listed"))?;
        for (name, path) in listed {
            if files::stat_raises(&path) {
                return defer_unported("a source copy Python cannot stat");
            }
            if !files::is_file(&path) || files::is_link(&path) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                return defer_unported("a source copy Python cannot stat");
            };
            found.push((name, meta.len()));
        }
        Ok(found)
    }

    /// Some entry other than `source.txt` ends in `.txt`.
    pub(super) fn has_text_besides_source(&self) -> bool {
        self.entries
            .iter()
            .any(|(name, _)| name != "source.txt" && suffix_lower(name) == ".txt")
    }

    /// `_largest_copy(folder, *patterns)`: the biggest regular file whose name ends in one of the suffixes, ties by
    /// name. `Err` is the hand-over for a name Python prints with its raw bytes.
    pub(super) fn largest(&self, suffixes: &[&str]) -> Result<Option<String>, Outcome> {
        let mut found = Vec::new();
        for suffix in suffixes {
            found.extend(self.copies(suffix)?);
        }
        let best = found.into_iter().max_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| files::code_points(&a.0).cmp(files::code_points(&b.0)))
        });
        match best {
            Some((name, _)) if files::has_stand_in(&name) => {
                defer_unported("a file name Python prints with its raw bytes")
            }
            other => Ok(other.map(|(name, _)| name)),
        }
    }

    /// The HTML copy `source.txt` is built from.
    pub(super) fn largest_page(&self) -> Result<Option<String>, Outcome> {
        self.largest(&[".html", ".htm"])
    }

    /// The PDF copy a conversion reads.
    pub(super) fn largest_pdf(&self) -> Result<Option<String>, Outcome> {
        self.largest(&[".pdf"])
    }
}

#[cfg(test)]
mod tests {
    use super::suffix_lower;

    #[test]
    fn the_suffix_is_pathlibs_in_lower_case() {
        assert_eq!(suffix_lower("a.TXT"), ".txt");
        assert_eq!(suffix_lower("a.b.Pdf"), ".pdf");
        for bare in [".txt", "a.", "a", "", "..", "x.tar."] {
            assert_eq!(suffix_lower(bare), "", "{bare:?}");
        }
    }
}
