//! How a message names a memory file that could not be read (`common.shown_path`, `common.shown_error`).

use crate::config::{self, Env};
use crate::files::resolve;
use std::path::Path;

const PROJECTS_DIR: &str = "projects";

/// The folders a shown path is made relative to, as `shown_path` reads them from the process.
#[derive(Debug, Clone, Copy)]
pub struct Bases<'a> {
    pub project: Option<&'a Path>,
    pub store: Option<&'a Path>,
    pub home: Option<&'a Path>,
}

/// A path for a message a model reads: relative to the project root, `projects/<slug>/<file>` for a file in a linked
/// folder of the store, `~/...` under the home, else the path itself.
#[must_use]
pub fn shown_path(path: &Path, bases: &Bases) -> String {
    let resolved = resolve(path);
    // (base, prefix, only under `projects/`)
    let candidates = [
        (bases.project, "", false),
        (bases.store, "", true),
        (bases.home, "~/", false),
    ];
    for (base, prefix, linked_only) in candidates {
        let Some(base) = base else { continue };
        let Ok(relative) = resolved.strip_prefix(resolve(base)) else {
            continue;
        };
        let parts: Vec<_> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        if linked_only && parts.first().is_none_or(|first| first != PROJECTS_DIR) {
            continue;
        }
        let relative = if parts.is_empty() {
            ".".to_owned()
        } else {
            parts.join("/")
        };
        return format!("{prefix}{relative}");
    }
    path.display().to_string()
}

/// [`shown_path`] with the store and the home `env` names.
pub(in crate::memories) fn shown_from(path: &Path, project: Option<&Path>, env: &Env) -> String {
    let store = config::resolve_store(None, env).ok().flatten();
    let home = config::expand_user("~", env).ok();
    let bases = Bases {
        project,
        store: store.as_deref(),
        home: home.as_deref(),
    };
    shown_path(path, &bases)
}

/// The message of a `Memory.error` (`ClassName: message`) without the class name.
#[must_use]
pub fn shown_error(error: &str) -> &str {
    match error.split_once(": ") {
        Some((head, rest)) if is_identifier(head) => rest,
        _ => error,
    }
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_alphabetic())
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn error_loses_its_class_name_only_when_it_is_one() {
        assert_eq!(shown_error("ScannerError: bad: thing"), "bad: thing");
        assert_eq!(shown_error("not a class: x"), "not a class: x");
        assert_eq!(shown_error("plain"), "plain");
    }

    #[test]
    fn path_is_relative_to_the_first_base_holding_it() {
        let project = PathBuf::from("/nonexistent-shown/proj");
        let store = PathBuf::from("/nonexistent-shown/store");
        let home = PathBuf::from("/nonexistent-shown");
        let bases = Bases {
            project: Some(&project),
            store: Some(&store),
            home: Some(&home),
        };
        let at = |p: &str| shown_path(Path::new(p), &bases);
        assert_eq!(at("/nonexistent-shown/proj/.memory/a.md"), ".memory/a.md");
        assert_eq!(
            at("/nonexistent-shown/store/projects/x/a.md"),
            "projects/x/a.md"
        );
        // a store file outside `projects/` falls through to the home
        assert_eq!(
            at("/nonexistent-shown/store/memories/a.md"),
            "~/store/memories/a.md"
        );
        assert_eq!(at("/elsewhere/a.md"), "/elsewhere/a.md");
    }
}
