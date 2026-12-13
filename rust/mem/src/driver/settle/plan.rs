//! What a `mem-settle` call decides before it touches anything: which store, where its state lives and, for `run`,
//! which runner, the environment of the session and of the `mem` calls, the brief. Each decision reads the world
//! (environment, files) and writes nothing; `None` hands the call to Python.

use super::cli::Args;
use crate::driver::jobs::{self, json::Json};
use crate::fallback;
use crate::installation;
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{is_file, resolve};
use mem_core::headless::mem_child_env;
use mem_core::platform::{executables, files};
use mem_core::py::{self, PyError};
use mem_core::runner::{self, Runner};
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
/// The brief inside the Python package, which Python reads at run time (`SYNTHESIZE_BRIEFS`).
const BRIEF_PATH: &str = "memory_cli/synthesize/briefs/settle-brief.md";
/// The same brief embedded when the binary is built (the wheel is built from the same tree), for a run with no
/// Python installation beside the binary; with one, its own copy is read, as Python does.
const BRIEF: &str = include_str!("../../../../../memory_cli/synthesize/briefs/settle-brief.md");
const LOCK_NAME: &str = "run.lock";

/// The store a call is about.
pub(super) enum Store {
    Found(PathBuf),
    /// No store, or a folder without the marker: what `no store at` shows (`None` prints as `None`).
    Missing(Option<String>),
}

/// A path as Python's `str(Path(...))` prints it: absolute and already in its normal form.
fn plain(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let normal: PathBuf = path.components().collect();
    (path.is_absolute() && normal.as_os_str() == path.as_os_str()).then_some(text)
}

/// `_requested_store` and the marker check of `main`; `None` for a path this port does not read the way Python does.
pub(super) fn store_of(args: &Args, env: &Env) -> Option<Store> {
    let store = match &args.store {
        Some(raw) => Some(resolve(&config::expand_user(raw, env).ok()?)),
        None => config::resolve_store(None, env).ok()?,
    };
    let Some(store) = store else {
        return Some(Store::Missing(None));
    };
    let shown = plain(&store)?.to_owned();
    Some(if is_file(&store.join(STORE_MARKER)) {
        Store::Found(store)
    } else {
        Store::Missing(Some(shown))
    })
}

/// `jobs.state_dir()` and `settle_dir`: where this store's settling runs keep their files.
pub(super) fn state_of(store: &Path, env: &Env) -> Option<PathBuf> {
    mem_core::session::store_dir(&config::state_dir(env)?, "settle", store).ok()
}

/// `runner.resolve_runner` for the sources Python reads: the flag (pinned as `MEM_RUNNER`), `MEM_RUNNER`, the
/// `runner` config file, `MEM_RUNNER_OPTION`. A value that is no runner is Python's `ValueError`, raised after the
/// lock and recorded as a `failed` status, so it stays an error here until the run reaches that point.
fn runner_choice(args: &Args, env: &Env) -> Result<Runner, PyError> {
    let config_line = config::config_line(env, "runner");
    runner::resolve(&[
        ("--runner", args.runner.as_deref().unwrap_or_default()),
        (
            "MEM_RUNNER",
            env.get_exact("MEM_RUNNER").unwrap_or_default(),
        ),
        (
            "the runner config file",
            config_line.as_deref().unwrap_or_default(),
        ),
        (
            "MEM_RUNNER_OPTION",
            env.get_exact("MEM_RUNNER_OPTION").unwrap_or_default(),
        ),
    ])
}

/// Everything a run needs, decided.
pub(super) struct RunPlan {
    /// The runner the settings name, or the `ValueError` Python raises for one that is no runner.
    pub runner: Result<Runner, PyError>,
    /// The process environment as Python's `os.environ` holds it (the flag pinned, the session's leftovers dropped).
    pub process: HashMap<String, String>,
    pub store: PathBuf,
    pub dir: PathBuf,
    pub claude: Option<String>,
    pub budget: f64,
    pub minutes: f64,
    /// The environment of the session (`run_env`).
    pub env: HashMap<String, String>,
    /// The environment of the `mem` calls (`resources.child_env` of the same).
    pub child_env: HashMap<String, String>,
    /// The `mem` binary beside this one.
    pub mem: PathBuf,
    /// The brief with its placeholders still in it.
    pub brief: String,
}

/// The process environment as text, with `MEM_RUNNER` pinned to the flag and (but for `--dry-run`, which Python
/// answers before its pop loop) the session's leftovers dropped;
/// `None` when a variable is not UTF-8 (Python passes it on as it is).
fn process_env(args: &Args, dry: bool) -> Option<HashMap<String, String>> {
    Some(pinned(process_vars()?, args.runner.as_deref(), dry))
}

/// `dict(os.environ)`; `None` when a variable is not UTF-8.
pub(super) fn process_vars() -> Option<HashMap<String, String>> {
    let mut vars = HashMap::new();
    for (name, value) in std::env::vars_os() {
        vars.insert(name.into_string().ok()?, value.into_string().ok()?);
    }
    Some(vars)
}

/// The pure part of `process_env`.
fn pinned(
    mut vars: HashMap<String, String>,
    flag: Option<&str>,
    dry: bool,
) -> HashMap<String, String> {
    if let Some(flag) = flag {
        vars.insert("MEM_RUNNER".to_owned(), flag.to_owned());
    }
    if !dry {
        vars.retain(|name, _| !SESSION_VARS.contains(&name.as_str()));
    }
    vars
}

/// `resources.child_env`: the folder that holds `memory_cli` first on `PYTHONPATH`, when there is a Python package
/// to name (an install with no `mem-py` has none: the `mem` it starts is this binary's sibling).
pub(super) fn child_env(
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
pub(super) fn sibling_mem() -> Option<PathBuf> {
    let name = if cfg!(windows) { "mem.exe" } else { "mem" };
    let found = std::env::current_exe().ok()?.parent()?.join(name);
    found.is_file().then_some(found)
}

/// A `{NAME}` placeholder in `text` (`re.findall(r"\{[A-Z_]+\}", text)`).
fn has_placeholder(text: &str) -> bool {
    text.match_indices('{').any(|(at, _)| {
        let rest = &text[at + 1..];
        let name = rest
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || *b == b'_')
            .count();
        name > 0 && rest[name..].starts_with('}')
    })
}

/// The status file reads as Python's `_attempt` and `_open_job` read it: a `failed` state compares its `finished` as
/// a number (`float()` of a text, or a list, is Python's), and a time that is an integer past `f64` raises there.
fn status_is_readable(status: &[(String, Json)]) -> bool {
    let get = |key: &str| status.iter().find(|(name, _)| name == key).map(|(_, v)| v);
    let huge = ["started", "finished"]
        .into_iter()
        .any(|key| matches!(get(key), Some(Json::Big(_))));
    let finished_ok = get("state") != Some(&Json::Str("failed".to_owned()))
        || get("finished").is_none_or(|v| !v.truthy() || jobs::number(Some(v)).is_some());
    !huge && finished_ok
}

/// Whether `jobs.take_run_lock(dir)` can succeed where nothing is made yet: the nearest folder that exists accepts
/// writes and no `run.lock` there is a link or refuses a read-write open. Python's failure there is a traceback.
fn lock_possible(dir: &Path) -> bool {
    let Some(base) = dir.ancestors().find(|folder| folder.exists()) else {
        return false;
    };
    if !base.is_dir() || !files::can_write(base) {
        return false;
    }
    let lock = dir.join(LOCK_NAME);
    match std::fs::symlink_metadata(&lock) {
        Err(_) => true,
        Ok(info) => {
            !info.is_symlink()
                && info.is_file()
                && std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock)
                    .is_ok()
        }
    }
}

/// Whether `runs` can be listed when it exists: Python's pruning raises on one that cannot, after the run folder is
/// made and the status written, which this port does not reproduce (`prune_runs_older` skips it).
fn runs_listable(runs: &Path) -> bool {
    !runs.is_dir() || std::fs::read_dir(runs).is_ok()
}

/// Where the Python package of this installation is, for `PYTHONPATH` of the `mem` calls.
pub(super) enum Package {
    /// No `mem-py` launcher sits beside this binary: no installation to name (every hand-over fails anyway).
    Absent,
    /// `PACKAGE_DIR.parent` of the installation the launcher names.
    At(PathBuf),
}

impl Package {
    /// The folder that leads `PYTHONPATH` of the `mem` calls, when there is one.
    pub(super) fn parent(&self) -> Option<&Path> {
        match self {
            Self::At(folder) => Some(folder),
            Self::Absent => None,
        }
    }
}

/// The package folder as Python's `PACKAGE_DIR.parent`; `None` when a launcher exists whose installation this
/// binary cannot read, so Python must answer.
pub(super) fn package_of(env: &Env) -> Option<Package> {
    if fallback::launcher().is_none() {
        return Some(Package::Absent);
    }
    installation::install(env).map(|install| Package::At(install.package_parent().to_owned()))
}

/// The decisions of `run`; `None` when Python must answer.
/// `dry`: a `--dry-run` only asks `mem settle due`, so what only a run needs (the brief, the lock, the run folder)
/// is not checked.
pub(super) fn run_plan(store: &Path, args: &Args, env: &Env, dry: bool) -> Option<RunPlan> {
    let package = package_of(env)?;
    run_plan_with(store, args, env, process_env(args, dry)?, &package, dry)
}

/// [`run_plan`] with the process environment `base` and the installation's `package` given (`os.environ` as
/// `cmd_run` reads it).
pub(super) fn run_plan_with(
    store: &Path,
    args: &Args,
    env: &Env,
    base: HashMap<String, String>,
    package: &Package,
    dry: bool,
) -> Option<RunPlan> {
    let runner = runner_choice(args, env);
    let brief = py::universal_newlines(&match package {
        _ if dry => String::new(),
        Package::At(folder) => std::fs::read_to_string(folder.join(BRIEF_PATH)).ok()?,
        Package::Absent => BRIEF.to_owned(),
    });
    let mem = sibling_mem()?;
    let dir = state_of(store, env)?;
    // a `{NAME}` left in the brief (or one a path would bring in) is an assertion failure after the run started
    if !dry
        && (has_placeholder(
            &brief
                .replace("{PAIRS_FILE}", "")
                .replace("{VERDICTS_FILE}", ""),
        ) || dir.to_string_lossy().contains('{'))
    {
        return None;
    }
    if !status_is_readable(&jobs::read_status(&dir).ok()?)
        || (!dry && (!lock_possible(&dir) || !runs_listable(&dir.join("runs"))))
    {
        return None;
    }
    let claude = args.claude.clone().or_else(|| {
        env.get("CLAUDE_CODE_EXECPATH")
            .map(str::to_owned)
            .or_else(|| {
                executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true)
            })
    });
    let memories = base
        .get("MEM_MEMORIES")
        .filter(|value| !value.is_empty())
        .cloned();
    let extra: Vec<(&str, &str)> = memories
        .iter()
        .map(|value| ("MEM_MEMORIES", value.as_str()))
        .collect();
    let env = mem_child_env(&base, store, &extra);
    Some(RunPlan {
        runner,
        process: base,
        store: store.to_owned(),
        dir,
        claude,
        budget: args.budget(),
        minutes: args.minutes(),
        child_env: child_env(env.clone(), package.parent()),
        env,
        mem,
        brief,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::plain;
    use super::{Args, Runner, child_env, has_placeholder, lock_possible, pinned, runner_choice};
    use mem_core::config::Env;
    #[cfg(unix)]
    use std::path::Path;

    #[test]
    fn a_dry_run_keeps_the_session_variables_and_a_run_drops_them() {
        let vars = || {
            ["CLAUDE_PID", "CLAUDE_ENV_FILE", "CLAUDE_OTHER", "HOME"]
                .map(|name| (name.to_owned(), "x".to_owned()))
                .into()
        };
        let mut kept: Vec<_> = pinned(vars(), Some("codex"), true).into_keys().collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                "CLAUDE_ENV_FILE",
                "CLAUDE_OTHER",
                "CLAUDE_PID",
                "HOME",
                "MEM_RUNNER"
            ]
        );
        let mut kept: Vec<_> = pinned(vars(), None, false).into_keys().collect();
        kept.sort();
        assert_eq!(kept, ["CLAUDE_OTHER", "HOME"]);
    }

    #[test]
    fn a_placeholder_is_an_upper_case_name_in_braces() {
        assert!(has_placeholder("a {SKILL_FILE} b"));
        assert!(!has_placeholder("{ \"a\": {\"b\": 1} } {lower} {} {A b}"));
    }

    #[test]
    fn the_package_folder_leads_pythonpath_only_when_there_is_one() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let base = || [("PYTHONPATH".to_owned(), format!("/x{sep}{sep}/y"))].into();
        let with = child_env(base(), Some(std::path::Path::new("/pkg")));
        assert_eq!(with["PYTHONPATH"], format!("/pkg{sep}/x{sep}/y"));
        assert_eq!(child_env(base(), None)["PYTHONPATH"], format!("/x{sep}/y"));
    }

    #[test]
    fn the_runner_comes_from_the_first_set_source_and_a_bad_one_is_an_error() {
        let with = |pairs: &[(&str, &str)], flag: Option<&str>| {
            let args = Args {
                runner: flag.map(str::to_owned),
                ..Args::default()
            };
            let mut all = vec![("XDG_CONFIG_HOME", "/nowhere")];
            all.extend_from_slice(pairs);
            runner_choice(&args, &Env::from_pairs(all))
        };
        assert_eq!(with(&[], None), Ok(Runner::Claude));
        assert_eq!(
            with(&[("MEM_RUNNER", " claude ")], None),
            Ok(Runner::Claude)
        );
        assert_eq!(
            with(&[("MEM_RUNNER", "codex")], Some("claude")),
            Ok(Runner::Claude)
        );
        assert_eq!(with(&[("MEM_RUNNER", " codex ")], None), Ok(Runner::Codex));
        assert_eq!(
            with(&[("MEM_RUNNER_OPTION", "codex")], None),
            Ok(Runner::Codex)
        );
        assert_eq!(with(&[("MEM_RUNNER", "  ")], None), Ok(Runner::Claude));
        assert_eq!(
            with(&[("MEM_RUNNER_OPTION", "bogus")], None)
                .unwrap_err()
                .message,
            "MEM_RUNNER_OPTION: runner 'bogus' is not one of claude, codex"
        );
    }

    #[test]
    fn a_run_lock_needs_a_writable_place_and_no_link() {
        let temp = tempfile::tempdir().unwrap();
        assert!(
            lock_possible(&temp.path().join("a/b/state")),
            "folders that do not exist yet are fine: nothing is made here"
        );
        let file = temp.path().join("plain");
        std::fs::write(&file, "x").unwrap();
        assert!(!lock_possible(&file.join("state")), "a file is no folder");
        #[cfg(unix)]
        {
            let dir = temp.path().join("state");
            std::fs::create_dir(&dir).unwrap();
            std::os::unix::fs::symlink(&file, dir.join("run.lock")).unwrap();
            assert!(!lock_possible(&dir), "a link as the lock is refused");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_is_plain_when_python_prints_it_unchanged() {
        assert_eq!(plain(Path::new("/a/b")), Some("/a/b"));
        for odd in ["/a//b", "/a/./b", "/a/b/", "rel"] {
            assert_eq!(plain(Path::new(odd)), None, "{odd}");
        }
    }
}
