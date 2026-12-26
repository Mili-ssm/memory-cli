//! What several commands of the pass read the same way (`jobs.py`, the argument defaults of
//! `entry/corroborate.py`).

use mem_core::config::{self, Env};
use mem_core::files::resolve;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// `DEFAULT_BUDGET`: USD per session.
pub(super) const DEFAULT_BUDGET: f64 = 0.25;

/// `Path(raw).expanduser()`, with this system's separators; the user part this build cannot expand is kept.
pub(super) fn expanded(raw: &OsStr, env: &Env) -> PathBuf {
    raw.to_str()
        .and_then(|text| config::expand_user(text, env).ok())
        .unwrap_or_else(|| PathBuf::from(raw))
        .components()
        .collect()
}

/// `jobs.repo_above`: the nearest folder, `folder` or an ancestor, that holds an entry named `.git`.
pub(super) fn repo_above(folder: &Path) -> Option<&Path> {
    folder
        .ancestors()
        .find(|each| fs::symlink_metadata(each.join(".git")).is_ok())
}

/// The file of `--sheet`, or the refusal: a sheet holds memory text and must not lie in a repository. An empty
/// value is no sheet.
pub(super) fn sheet_of(given: Option<&OsStr>, env: &Env) -> Result<Option<PathBuf>, String> {
    let Some(given) = given.filter(|given| !given.is_empty()) else {
        return Ok(None);
    };
    let sheet = match given.to_str() {
        Some(text) => config::expand_user(text, env)
            .map_err(|_| format!("--sheet {text}: that user's home is not known"))?,
        None => PathBuf::from(given),
    };
    match resolve(&sheet).parent().and_then(repo_above) {
        Some(repo) => Err(format!(
            "--sheet is inside a repository ({}); the sheet holds memory text",
            repo.display()
        )),
        None => Ok(Some(sheet.components().collect())),
    }
}
