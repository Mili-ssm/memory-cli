//! The `PATH` arguments of `mem check`: the notes or folders whose problems are printed (`read._scopes`,
//! `read._in_scopes`).

use crate::files;
use crate::notes::Stop;
use std::path::Path;

/// The hub-relative form of each argument, which must be an existing file or folder inside the hub.
///
/// # Errors
/// [`Stop::Message`] with Python's text for the first argument that is not; [`Stop::Unsupported`] for a path
/// whose resolution this port does not reproduce (not UTF-8, a NUL).
pub(in crate::notes) fn resolve(root: &Path, paths: &[String]) -> Result<Vec<String>, Stop> {
    let hub = files::real_path(root).map_err(|_| Stop::Unsupported)?;
    let mut found = Vec::new();
    for arg in paths {
        if arg.contains('\0') {
            return Err(Stop::Unsupported);
        }
        let asked = Path::new(arg);
        let joined = if asked.is_absolute() {
            asked.to_owned()
        } else {
            root.join(asked)
        };
        let inside = files::real_path(&joined)
            .ok()
            .and_then(|path| path.strip_prefix(&hub).ok().map(Path::to_owned));
        let Some(inside) = inside else {
            return Err(Stop::Message(format!(
                "no such file or folder in the hub: {arg}"
            )));
        };
        let parts = inside
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
            .ok_or(Stop::Unsupported)?;
        found.push(if parts.is_empty() {
            ".".to_owned()
        } else {
            parts.join("/")
        });
    }
    Ok(found)
}

/// Whether the problem path `rel` lies in one of `scopes` (no scope means everywhere).
pub(in crate::notes) fn contains(scopes: &[String], rel: &str) -> bool {
    scopes.is_empty()
        || scopes.iter().any(|scope| {
            scope == "."
                || scope == rel
                || rel
                    .strip_prefix(scope.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        })
}

#[cfg(test)]
mod tests {
    use super::contains;

    #[test]
    fn a_scope_holds_itself_and_what_is_below_it() {
        let scopes = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert!(contains(&[], "a/b.md"));
        assert!(contains(&scopes(&["."]), "a/b.md"));
        assert!(contains(&scopes(&["a"]), "a/b.md"));
        assert!(contains(&scopes(&["a/b.md"]), "a/b.md"));
        assert!(!contains(&scopes(&["a"]), "ab/c.md"));
    }
}
