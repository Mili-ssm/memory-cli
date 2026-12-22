//! What several commands of the pass read the same way (`jobs.py`, the argument defaults of
//! `entry/corroborate.py`) and the one writer of `log.jsonl`.

use mem_core::config::{self, Env};
use mem_core::files::resolve;
use mem_core::platform::{executables, files};
use mem_core::py::{self, json::Mode, json::value::PyValue};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// `DEFAULT_BUDGET`: USD per session.
pub(super) const DEFAULT_BUDGET: f64 = 0.25;

/// `jobs.budget_of`: a finite number above 0, else the default.
pub(super) fn budget_of(value: Option<&str>) -> f64 {
    value
        .and_then(py::float)
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

/// `--claude`, else `CLAUDE_CODE_EXECPATH`, else the `claude` on the `PATH`; `None` when it is empty or not found.
pub(super) fn claude_of(flag: Option<&str>, env: &Env) -> Option<String> {
    flag.map(str::to_owned)
        .or_else(|| {
            env.get("CLAUDE_CODE_EXECPATH")
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
        .filter(|claude| !claude.is_empty())
}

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

/// `jobs.append_log`: `line` as one line of `log.jsonl` in the state folder.
pub(super) fn append_log(cdir: &Path, line: &[(String, PyValue)]) -> io::Result<()> {
    files::private_dir(cdir)?;
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let text = PyValue::dumps_pairs(line, Mode::Utf8);
    options
        .open(cdir.join("log.jsonl"))?
        .write_all(format!("{text}\n").as_bytes())
}
