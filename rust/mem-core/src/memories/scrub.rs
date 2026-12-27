//! A path of one project as another shows it, and the messages reworded that way (`move.py`: `relative_path`,
//! `scrub`).

use std::path::{Component, Path, PathBuf};

/// The normal components of an absolute path with no `..`; `None` for any other.
fn plain(path: &Path) -> Option<Vec<Component<'_>>> {
    let parts: Vec<_> = path
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    let rooted = path.is_absolute() && !parts.contains(&Component::ParentDir);
    rooted.then_some(parts)
}

/// `move.relative_path`: the path of project `of` from project `start` in POSIX form (`os.path.relpath`); `None`
/// for a path that is not absolute and plain.
pub(in crate::memories) fn relative_path(of: &Path, start: &Path) -> Option<String> {
    let (of, start) = (plain(of)?, plain(start)?);
    // `ntpath.relpath` compares without case and raises across drives
    let same = |a: &Component<'_>, b: &Component<'_>| {
        a == b || (cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
    };
    if cfg!(windows)
        && !of
            .first()
            .zip(start.first())
            .is_some_and(|(a, b)| same(a, b))
    {
        return None;
    }
    let common = of
        .iter()
        .zip(&start)
        .take_while(|(a, b)| same(a, b))
        .count();
    let mut parts: Vec<String> = start[common..].iter().map(|_| "..".to_owned()).collect();
    parts.extend(
        of[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    Some(if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    })
}

/// What `move.scrub` needs to word a message from the project `start`: the roots it names and the home folder.
pub(in crate::memories) struct Scrub {
    pub(in crate::memories) roots: Vec<PathBuf>,
    pub(in crate::memories) home: PathBuf,
    pub(in crate::memories) start: PathBuf,
}

impl Scrub {
    /// `move.scrub`: each root and the home folder, longest first, replaced by its path from `start` (`~` for the
    /// home folder). A root that is no plain absolute path has no such form and stays as it is.
    pub(in crate::memories) fn apply(&self, message: &str) -> String {
        let mut paths: Vec<&Path> = Vec::new();
        for path in self.roots.iter().chain([&self.home]) {
            if !paths.contains(&path.as_path()) {
                paths.push(path);
            }
        }
        paths.sort_by_key(|path| std::cmp::Reverse(path.to_string_lossy().chars().count()));
        paths.into_iter().fold(message.to_owned(), |text, path| {
            let shown = if path == self.home {
                Some("~".to_owned())
            } else {
                relative_path(path, &self.start)
            };
            shown.map_or(text.clone(), |shown| {
                text.replace(path.to_string_lossy().as_ref(), &shown)
            })
        })
    }
}

// POSIX paths: on Windows they are not absolute
#[cfg(all(test, unix))]
mod tests {
    use super::{Scrub, relative_path};
    use std::path::{Path, PathBuf};

    fn rel(of: &str, start: &str) -> Option<String> {
        relative_path(Path::new(of), Path::new(start))
    }

    #[test]
    fn a_path_is_shown_from_another_as_relpath_does() {
        assert_eq!(rel("/h/ws", "/h/ws/proj").as_deref(), Some(".."));
        assert_eq!(rel("/h/ws/proj/c", "/h/ws/proj").as_deref(), Some("c"));
        assert_eq!(rel("/h/a/x", "/h/ws/proj").as_deref(), Some("../../a/x"));
        assert_eq!(rel("/h/ws", "/h/ws").as_deref(), Some("."));
    }

    #[test]
    fn a_path_that_is_not_plain_has_no_relative_form() {
        assert_eq!(rel("h/ws", "/h/ws/proj"), None);
        assert_eq!(rel("/h/ws/../x", "/h/ws/proj"), None);
    }

    fn scrub(roots: &[&str]) -> Scrub {
        Scrub {
            roots: roots.iter().map(PathBuf::from).collect(),
            home: PathBuf::from("/h"),
            start: PathBuf::from("/h/ws/proj"),
        }
    }

    #[test]
    fn a_message_shows_each_root_from_the_project_longest_first() {
        let scrub = scrub(&["/h/ws", "/h/ws/proj"]);
        assert_eq!(
            scrub.apply(
                "[Errno 13] Permission denied: '/h/ws/proj/a.md' and '/h/ws/b.md' and '/h/c'"
            ),
            "[Errno 13] Permission denied: './a.md' and '../b.md' and '~/c'"
        );
    }

    #[test]
    fn a_root_that_is_the_home_folder_is_shown_as_a_tilde() {
        assert_eq!(scrub(&["/h", "/h/ws"]).apply("/h/x /h/ws/y"), "~/x ../y");
    }
}
