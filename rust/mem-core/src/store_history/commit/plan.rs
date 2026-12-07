//! The pure decisions of the commit: which paths fail the validator, which are held back, which old paths a held
//! rename drags along, which files are never staged.

/// `invalid_changed`'s answer for `paths`: those the validator found a problem in, or inside a folder it named.
pub(super) fn failing(paths: &[String], bad: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| {
            bad.iter().any(|b| {
                *path == b
                    || path
                        .strip_prefix(b.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
        })
        .cloned()
        .collect()
}

/// `sorted(set(bad) | changed)`: the paths to unstage.
pub(super) fn held_list(failed: &[String], changed: &[String]) -> Vec<String> {
    let mut held: Vec<String> = failed.iter().chain(changed).cloned().collect();
    held.sort();
    held.dedup();
    held
}

/// `_rename_sources`: the old paths of the staged renames whose new path is held (`git diff --cached -M
/// --name-status -z`), because resetting only the new side would commit the deletion.
pub(super) fn rename_sources(name_status: &str, held: &[String]) -> Vec<String> {
    let fields: Vec<&str> = name_status.split('\0').collect();
    let mut sources = Vec::new();
    let mut at = 0;
    while let Some(status) = fields.get(at).filter(|field| !field.is_empty()) {
        let first = status.chars().next().unwrap_or(' ');
        let width = if matches!(first, 'R' | 'C') { 3 } else { 2 };
        if first == 'R'
            && let (Some(old), Some(new)) = (fields.get(at + 1), fields.get(at + 2))
            && held.iter().any(|path| path == new)
        {
            sources.push((*old).to_owned());
        }
        at += width;
    }
    sources
}

/// `git add` fails when an exclude pathspec names an ignored file, so the oversized paths are excluded literally.
pub(super) fn exclude_args(oversized: &[String]) -> Vec<String> {
    oversized
        .iter()
        .map(|rel| format!(":(exclude,literal){rel}"))
        .collect()
}

/// `fnmatch(name, ".*.tmp")`: `fnmatch` folds case on Windows only.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "fnmatch folds case on Windows only, and the name is lowered there"
)]
pub(super) fn is_ignored_tmp(name: &str, windows: bool) -> bool {
    let name = if windows {
        name.to_lowercase()
    } else {
        name.to_owned()
    };
    name.len() >= 5 && name.starts_with('.') && name.ends_with(".tmp")
}

#[cfg(test)]
mod tests {
    use super::{exclude_args, failing, held_list, is_ignored_tmp, rename_sources};

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn a_problem_names_a_path_or_a_folder_above_it() {
        let paths = owned(&["a/x.md", "ab/y.md", "b.md"]);
        assert_eq!(failing(&paths, &owned(&["a"])), owned(&["a/x.md"]));
        assert_eq!(failing(&paths, &owned(&["b.md"])), owned(&["b.md"]));
        assert_eq!(failing(&paths, &[]), owned(&[]));
    }

    #[test]
    fn the_held_paths_are_sorted_and_unique() {
        let held = held_list(&owned(&["b", "a"]), &owned(&["a", "c"]));
        assert_eq!(held, owned(&["a", "b", "c"]));
    }

    #[test]
    fn a_held_rename_drags_its_old_path() {
        let text =
            "R100\0old.md\0new.md\0M\0other.md\0R090\0from.md\0to.md\0C100\0src.md\0new.md\0";
        assert_eq!(
            rename_sources(text, &owned(&["new.md"])),
            owned(&["old.md"])
        );
        assert_eq!(
            rename_sources(text, &owned(&["new.md", "to.md"])),
            owned(&["old.md", "from.md"])
        );
        assert_eq!(rename_sources(text, &owned(&["other.md"])), owned(&[]));
        assert_eq!(rename_sources("", &owned(&["x"])), owned(&[]));
    }

    #[test]
    fn oversized_files_are_excluded_literally() {
        assert_eq!(
            exclude_args(&owned(&["big.bin"])),
            owned(&[":(exclude,literal)big.bin"])
        );
    }

    #[test]
    fn the_temporary_files_of_a_writer_are_ignored() {
        for yes in [".x.tmp", "..tmp", ".a.b.tmp"] {
            assert!(is_ignored_tmp(yes, false), "{yes}");
        }
        for no in [".tmp", "x.tmp", ".x.tmpx", ".md"] {
            assert!(!is_ignored_tmp(no, false), "{no}");
        }
        assert!(is_ignored_tmp(".X.TMP", true));
        assert!(!is_ignored_tmp(".X.TMP", false));
    }
}
