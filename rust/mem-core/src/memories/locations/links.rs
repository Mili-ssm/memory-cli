//! The projects a store links (`project_links.read_links`): the `link:` mapping of
//! `<store>/projects/<slug>/mem-project.yaml`.

use super::Refusal;
use crate::files::is_dir;
use crate::platform::safe_io::read_bounded;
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
    /// The mark's value as `mem projects list` prints it; empty for a live link.
    pub since: String,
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
        since: match get(mapping, "unlinked") {
            Some(Value::Date(day)) => day.clone(),
            Some(Value::Str(text)) => text.clone(),
            _ => String::new(),
        },
    }
}

/// What one project folder yields: its link, and whether Python reads the folder with no problem (a problem makes
/// `read_links` report it, and the automatic link refuse).
struct Folder {
    link: Option<Link>,
    /// `None` when this port cannot tell what Python's reading would report.
    clean: Option<bool>,
}

const NONE: Folder = Folder {
    link: None,
    clean: Some(true),
};

const PROBLEM: Folder = Folder {
    link: None,
    clean: Some(false),
};

/// `_unlinked`'s validity: no value, a date, or a text that is one. Text in another shape may be read by Python's
/// own date parser: `None`.
fn unlinked_is_valid(value: Option<&Value>) -> Option<bool> {
    match value {
        None | Some(Value::Null | Value::Date(_) | Value::DateTime { .. }) => Some(true),
        Some(Value::Str(text)) => {
            let text = crate::py::strip(text);
            let plain = text.len() == 10
                && text.char_indices().all(|(i, c)| {
                    if i == 4 || i == 7 {
                        c == '-'
                    } else {
                        c.is_ascii_digit()
                    }
                });
            plain.then_some(true)
        }
        Some(_) => Some(false),
    }
}

/// `_read_folder`: the link of one project folder, if its file holds one. A missing file holds none. A file that
/// is oversized, symlinked, undecodable or not a mapping holds none and is a problem. YAML this port cannot read
/// is [`Refusal::Python`]: another parser may read it.
#[expect(clippy::unnecessary_wraps, reason = "the callers read a `Result`")]
fn read_folder(slug: &str, folder: &Path) -> Result<Folder, Refusal> {
    let file = folder.join(PROJECT_FILE);
    match std::fs::symlink_metadata(&file) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(NONE),
        Err(_) => return Ok(PROBLEM),
    }
    let Ok(bytes) = read_bounded(&file, MAX_BYTES, false) else {
        return Ok(PROBLEM);
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(PROBLEM);
    };
    let Ok(doc) = load(&text, Profile::Safe) else {
        warn(&file, "it is not YAML this build reads");
        return Ok(PROBLEM);
    };
    let pairs = match doc {
        Value::Null => return Ok(NONE),
        Value::Map(pairs) => pairs,
        _ => return Ok(PROBLEM),
    };
    Ok(match get(&pairs, "link") {
        Some(Value::Map(mapping)) => Folder {
            link: Some(link_of(slug, folder, mapping)),
            clean: unlinked_is_valid(get(mapping, "unlinked")),
        },
        Some(Value::Null) | None => NONE,
        Some(_) => PROBLEM,
    })
}

/// One line for a store entry that is left out.
fn warn(path: &Path, why: &str) {
    crate::platform::text_mode::write_stderr(&format!(
        "mem: skipping {}: {why}.\n",
        path.display()
    ));
}

/// `read_links` with its problems: every project folder of the store with a `link:` mapping, in slug order, and
/// whether Python reads them all with no problem (`None` when this port cannot tell). An unreadable `projects/`
/// folder is a problem.
pub(super) fn read_links_checked(store: &Path) -> Result<(Vec<Link>, Option<bool>), Refusal> {
    let entries = match std::fs::read_dir(store.join(PROJECTS_DIR)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Some(true)));
        }
        Err(_) => return Ok((Vec::new(), Some(false))),
    };
    let mut folders = Vec::new();
    let mut unnamed = false;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_dir(&path) {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            warn(&path, "its name is not UTF-8");
            unnamed = true;
            continue;
        };
        folders.push((name, path));
    }
    folders.sort();
    let (mut links, mut clean) = (Vec::new(), Some(!unnamed));
    for (name, path) in &folders {
        let found = read_folder(name, path)?;
        links.extend(found.link);
        clean = match (clean, found.clean) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
    }
    Ok((links, clean))
}

/// `read_links`: every project folder of the store with a `link:` mapping, in slug order. An unreadable
/// `projects/` folder has none.
#[cfg(test)]
pub(super) fn read_links(store: &Path) -> Result<Vec<Link>, Refusal> {
    read_links_checked(store).map(|(links, _)| links)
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
    use super::{PROJECT_FILE, PROJECTS_DIR, read_links, read_links_checked};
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
    fn a_broken_settings_file_links_nothing() {
        let store = tempfile::tempdir().unwrap();
        project(store.path(), "bad", "link: [oops\n");
        assert_eq!(read_links(store.path()).map(|links| links.len()), Ok(0));
    }

    #[test]
    fn a_null_unlinked_does_not_tombstone() {
        let store = tempfile::tempdir().unwrap();
        project(store.path(), "a", "link:\n  unlinked:\n  remotes: []\n");
        assert!(!read_links(store.path()).unwrap()[0].unlinked);
    }

    #[test]
    fn what_python_reports_as_a_problem_is_not_clean() {
        for (text, clean) in [
            ("forget_after: 3\n", Some(true)),
            ("", Some(true)),
            ("link:\n  remotes: []\n  unlinked: 2026-01-01\n", Some(true)),
            ("- a\n", Some(false)),
            ("link: yes\n", Some(false)),
            ("link:\n  unlinked: 7\n", Some(false)),
            ("link:\n  unlinked: 'x y'\n", None),
        ] {
            let store = tempfile::tempdir().unwrap();
            project(store.path(), "a", text);
            assert_eq!(read_links_checked(store.path()).unwrap().1, clean, "{text}");
        }
        let store = tempfile::tempdir().unwrap();
        assert_eq!(read_links_checked(store.path()).unwrap().1, Some(true));
        project(store.path(), "big", &format!("# {}\n", "x".repeat(5000)));
        assert_eq!(read_links_checked(store.path()).unwrap().1, Some(false));
    }
}
