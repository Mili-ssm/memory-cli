//! The projects a store links (`project_links.read_links`): the `link:` mapping of
//! `<store>/projects/<slug>/mem-project.yaml`.

use super::Refusal;
use crate::files::is_dir;
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::yaml::{Profile, Value, load};
use std::path::{Path, PathBuf};

const PROJECTS_DIR: &str = "projects";
const PROJECT_FILE: &str = "mem-project.yaml";
/// `project_file.MAX_BYTES`.
const MAX_BYTES: u64 = 4 * 1024;

/// A linked project: the store folder `slug` names and the remotes it answers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub slug: String,
    pub folder: PathBuf,
    pub remotes: Vec<String>,
    /// Carries an `unlinked` mark (a tombstone, whatever its value): the link no longer resolves.
    pub unlinked: bool,
}

fn get<'a>(map: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    map.iter()
        .find_map(|(k, v)| matches!(k, Value::Str(s) if s == key).then_some(v))
}

fn link_of(slug: &str, folder: &Path, mapping: &[(Value, Value)]) -> Link {
    let remotes = match get(mapping, "remotes") {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Str(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    Link {
        slug: slug.to_owned(),
        folder: folder.to_owned(),
        remotes,
        unlinked: get(mapping, "unlinked").is_some_and(|v| *v != Value::Null),
    }
}

/// `_read_folder`: the link of one project folder, if its file holds one. A missing, oversized, symlinked or
/// undecodable file holds none. YAML this port cannot read is [`Refusal::Python`]: another parser may read it.
fn read_folder(slug: &str, folder: &Path) -> Result<Option<Link>, Refusal> {
    let bytes = match read_bounded(&folder.join(PROJECT_FILE), MAX_BYTES, false) {
        Ok(bytes) => bytes,
        Err(SafeIoError::Io(_) | SafeIoError::Unsafe(_) | SafeIoError::TooLarge(_)) => {
            return Ok(None);
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(None);
    };
    let doc = load(&text, Profile::Safe)
        .map_err(|_| Refusal::Python("a mem-project.yaml this port cannot read".to_owned()))?;
    let Value::Map(pairs) = doc else {
        return Ok(None);
    };
    Ok(match get(&pairs, "link") {
        Some(Value::Map(mapping)) => Some(link_of(slug, folder, mapping)),
        _ => None,
    })
}

/// `read_links`: every project folder of the store with a `link:` mapping, in slug order. An unreadable
/// `projects/` folder has none.
pub(super) fn read_links(store: &Path) -> Result<Vec<Link>, Refusal> {
    let Ok(entries) = std::fs::read_dir(store.join(PROJECTS_DIR)) else {
        return Ok(Vec::new());
    };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_dir(&path) {
            continue;
        }
        // `Path` sorts such a name by surrogate escapes, which this port does not rebuild.
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Refusal::Python("a project folder name that is not UTF-8".to_owned()))?;
        folders.push((name, path));
    }
    folders.sort();
    let mut links = Vec::new();
    for (name, path) in &folders {
        links.extend(read_folder(name, path)?);
    }
    Ok(links)
}

/// `find_by_remote`: the first link in slug order that lists `remote`, unlinked ones included.
pub(super) fn find_by_remote<'a>(
    links: impl IntoIterator<Item = &'a Link>,
    remote: &str,
) -> Option<&'a Link> {
    links
        .into_iter()
        .filter(|link| link.remotes.iter().any(|r| r == remote))
        .min_by(|a, b| a.slug.cmp(&b.slug))
}

#[cfg(test)]
mod tests {
    use super::{PROJECT_FILE, PROJECTS_DIR, Refusal, read_links};
    use std::fs;
    use std::path::Path;

    fn project(store: &Path, slug: &str, text: &str) {
        let folder = store.join(PROJECTS_DIR).join(slug);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(PROJECT_FILE), text).unwrap();
    }

    #[test]
    fn links_are_the_link_mappings_in_slug_order() {
        let store = tempfile::tempdir().unwrap();
        let path = store.path();
        project(
            path,
            "b",
            "link:\n  remotes: [x.org/b, 3, y.org/b]\n  unlinked: 2026-01-01\n",
        );
        project(path, "a", "name: only\nlink:\n  remotes: [x.org/a]\n");
        project(path, "plain", "forget_after: 3\n");
        project(path, "scalar", "link: yes\n");
        project(path, "list", "- a\n");
        fs::create_dir_all(path.join(PROJECTS_DIR).join("nofile")).unwrap();
        fs::write(path.join(PROJECTS_DIR).join("afile"), "x").unwrap();
        project(
            path,
            "big",
            &format!("link: {{remotes: [x.org/big]}}\n# {}\n", "x".repeat(5000)),
        );
        let links = read_links(path).unwrap();
        let seen: Vec<_> = links
            .iter()
            .map(|l| (l.slug.as_str(), l.remotes.clone(), l.unlinked))
            .collect();
        assert_eq!(
            seen,
            [
                ("a", vec!["x.org/a".to_owned()], false),
                ("b", vec!["x.org/b".to_owned(), "y.org/b".to_owned()], true)
            ]
        );
        assert_eq!(links[0].folder, path.join(PROJECTS_DIR).join("a"));
    }

    #[test]
    fn broken_yaml_is_left_to_python() {
        let store = tempfile::tempdir().unwrap();
        project(store.path(), "bad", "link: [oops\n");
        assert!(matches!(read_links(store.path()), Err(Refusal::Python(_))));
    }

    #[test]
    fn a_null_unlinked_does_not_tombstone() {
        let store = tempfile::tempdir().unwrap();
        project(store.path(), "a", "link:\n  unlinked:\n  remotes: []\n");
        assert!(!read_links(store.path()).unwrap()[0].unlinked);
    }
}
