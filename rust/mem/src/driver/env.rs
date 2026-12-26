//! The environment a driver run builds, and the installation it finds beside the binary: the variables of the session
//! that started it, the environment of the `mem` calls (`resources.child_env`), the `mem` next to this binary and the
//! Python package a `mem` call may fall back on.

use crate::fallback;
use crate::installation;
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{self, is_file};
use mem_core::memories::GLOBAL_DIR;
use mem_core::platform::executables;
use mem_core::py;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `SESSION_VARS`: left over from the session that started this process; the run drops them.
const SESSION_VARS: [&str; 8] = [
    "CLAUDE_ENV_FILE",
    "CLAUDE_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_DATA",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_PID",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];
/// `headless.SESSION_VARS`: the shorter list `mem-research` pops from its own environment.
const HEADLESS_VARS: [&str; 6] = [
    "CLAUDE_ENV_FILE",
    "CLAUDE_PID",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

/// `for name in headless.SESSION_VARS: os.environ.pop(name)`: the variables of the session that started this process.
pub(crate) fn without_headless_vars(vars: &mut HashMap<String, String>) {
    vars.retain(|name, _| !HEADLESS_VARS.contains(&name.as_str()));
}

/// The store a call names: `--store` (`~` expanded, resolved), else the one `mem` resolves (`config.resolve_store`).
/// It is not yet known to be a store: the caller looks for its marker. `None` for a `~` form this port does not
/// expand.
pub(crate) fn resolve_store(given: Option<&str>, env: &Env) -> Option<PathBuf> {
    match given {
        Some(raw) => config::expand_user(raw, env)
            .ok()
            .map(|path| files::resolve(&path)),
        None => config::resolve_store(None, env).ok().flatten(),
    }
}

/// The session's leftovers dropped from `vars`.
pub(crate) fn without_session_vars(vars: &mut HashMap<String, String>) {
    vars.retain(|name, _| !SESSION_VARS.contains(&name.as_str()));
}

/// The four folders a self-check puts its data under, by variable.
pub(crate) const CHECK_FOLDERS: [(&str, &str); 4] = [
    ("MEM_DATA", "data"),
    ("XDG_DATA_HOME", "share"),
    ("MEM_PROJECT", "project"),
    ("XDG_CONFIG_HOME", "cfg"),
];

/// A self-check's `os.environ` after its overrides: the four folders under `tmp`, no `MEM_MEMORIES`.
pub(crate) fn check_env(mut vars: HashMap<String, String>, tmp: &Path) -> HashMap<String, String> {
    for (name, folder) in CHECK_FOLDERS {
        vars.insert(
            name.to_owned(),
            tmp.join(folder).to_string_lossy().into_owned(),
        );
    }
    vars.remove("MEM_MEMORIES");
    vars
}

/// `dict(os.environ)`; `None` when a variable is not UTF-8.
pub(crate) fn process_vars() -> Option<HashMap<String, String>> {
    let mut vars = HashMap::new();
    for (name, value) in std::env::vars_os() {
        vars.insert(name.into_string().ok()?, value.into_string().ok()?);
    }
    Some(vars)
}

/// `resources.child_env`: the folder that holds `memory_cli` first on `PYTHONPATH`, when there is a Python package
/// to name (an install with no `mem-py` has none: the `mem` it starts is this binary's sibling).
pub(crate) fn child_env(
    mut env: HashMap<String, String>,
    package_parent: Option<&Path>,
) -> HashMap<String, String> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let mut parts: Vec<String> = package_parent
        .map(|folder| folder.to_string_lossy().into_owned())
        .into_iter()
        .collect();
    parts.extend(
        env.get("PYTHONPATH")
            .map(String::as_str)
            .unwrap_or_default()
            .split(separator)
            .filter(|part| !part.is_empty())
            .map(str::to_owned),
    );
    env.insert("PYTHONPATH".to_owned(), parts.join(separator));
    if cfg!(windows) {
        env.entry("PYTHONUTF8".to_owned())
            .or_insert_with(|| "1".to_owned());
    }
    executables::harden_env(&mut env);
    env
}

/// The `mem` file in the folder of this binary.
pub(crate) fn sibling_mem() -> Option<PathBuf> {
    let name = if cfg!(windows) { "mem.exe" } else { "mem" };
    let found = std::env::current_exe().ok()?.parent()?.join(name);
    found.is_file().then_some(found)
}

/// Where the Python package of this installation is, for `PYTHONPATH` of the `mem` calls.
pub(crate) enum Package {
    /// No `mem-py` launcher sits beside this binary, or a caller that needs no Python could not read its installation: no installation to name (every hand-over fails anyway).
    Absent,
    /// `PACKAGE_DIR.parent` of the installation the launcher names.
    At(PathBuf),
}

impl Package {
    /// The folder that leads `PYTHONPATH` of the `mem` calls, when there is one.
    pub(crate) fn parent(&self) -> Option<&Path> {
        match self {
            Self::At(folder) => Some(folder),
            Self::Absent => None,
        }
    }
}

/// The package folder as Python's `PACKAGE_DIR.parent`; `None` when a launcher exists whose installation this
/// binary cannot read, so Python must answer.
pub(crate) fn package_of(env: &Env) -> Option<Package> {
    if fallback::launcher().is_none() {
        return Some(Package::Absent);
    }
    installation::install(env).map(|install| Package::At(install.package_parent().to_owned()))
}

/// `locations.global_memories_root`: the folder of global memories, as the background commands see it.
pub(crate) fn global_memories(env: &Env) -> Option<PathBuf> {
    let configured = || {
        let file = config::config_dir(env)?.join("memories");
        let text = String::from_utf8(std::fs::read(file).ok()?).ok()?;
        py::splitlines(&text)
            .into_iter()
            .map(py::strip)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    if let Some(named) = env
        .get("MEM_MEMORIES")
        .map(str::to_owned)
        .or_else(configured)
    {
        if named == "~" || named.starts_with("~/") {
            return match env.get("HOME") {
                Some(home) => Some(Path::new(home).join(named.get(2..).unwrap_or_default())),
                None => config::expand_user(&named, env).ok(),
            };
        }
        return Some(PathBuf::from(named));
    }
    let store = config::resolve_store(None, env).ok().flatten()?;
    (store.is_dir() && is_file(&store.join(STORE_MARKER))).then(|| store.join(GLOBAL_DIR))
}

#[cfg(test)]
mod tests {
    use super::{CHECK_FOLDERS, check_env, child_env};
    use std::path::Path;

    #[test]
    fn the_check_environment_is_the_process_one_with_four_folders_and_no_memories_folder() {
        let tmp = Path::new("/t");
        let vars = [("HOME", "/h"), ("MEM_MEMORIES", "/m"), ("MEM_DATA", "/x")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        let env = check_env(vars, tmp);
        assert_eq!(env["HOME"], "/h");
        assert!(!env.contains_key("MEM_MEMORIES"));
        for (name, folder) in CHECK_FOLDERS {
            assert_eq!(Path::new(&env[name]), tmp.join(folder), "{name}");
        }
    }

    #[test]
    fn the_package_folder_leads_pythonpath_only_when_there_is_one() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let base = || [("PYTHONPATH".to_owned(), format!("/x{sep}{sep}/y"))].into();
        let with = child_env(base(), Some(std::path::Path::new("/pkg")));
        assert_eq!(with["PYTHONPATH"], format!("/pkg{sep}/x{sep}/y"));
        assert_eq!(child_env(base(), None)["PYTHONPATH"], format!("/x{sep}/y"));
    }
}
