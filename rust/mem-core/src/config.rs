//! Where the note store is: the Rust twin of `memory_cli/core/config.py`, one resolution for every entry point.
//!
//! Precedence, highest first: `--root`, `MEM_STORE` (empty counts as unset), the first line of `agent-memory/store`
//! under the config folder (stripped), then the default store, which counts only when it holds `mem-store.yaml`.
//! With neither `HOME` nor `XDG_DATA_HOME` there is no default store.
//!
//! Every rule takes the environment as an [`Env`] (only [`Env::from_process`] reads the process's), and each rule
//! that depends on the platform has a `_for` form that takes `windows`, so tests prove both rules on any host. Not
//! pure: the store-file rule reads `agent-memory/store`, and the folder rules ask the account home when `Env` lacks
//! one. `config` sits below `platform` in the module order, so it spells the platform as `cfg!(windows)`.
//!
//! Also holds the test clock pins: [`now`] (`MEM_TEST_NOW` under `MEM_TEST_CLOCK=1`) and [`is_day`], the check
//! that `MEM_TODAY` is a real `YYYY-MM-DD` day.

use crate::files;
use crate::py;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const STORE_MARKER: &str = "mem-store.yaml";
const APP_DIR: &str = "agent-memory";

/// The process environment as text; a variable that is not UTF-8 is read as unset by [`Env::get`], and its name is
/// recorded (see [`Env::is_unreadable`]) so a caller that must match Python's bytes can defer.
#[derive(Debug, Clone, Default)]
pub struct Env(HashMap<String, String>, Vec<String>);

impl Env {
    /// The process environment; on Windows the names are upper-cased, as Python's `os.environ` keys them (the
    /// system treats names as case-insensitive, so `LocalAppData` is `LOCALAPPDATA`).
    #[must_use]
    pub fn from_process() -> Self {
        Self::from_vars(cfg!(windows), std::env::vars_os())
    }

    /// The environment of `vars` (as the process lists them), names upper-cased with `windows`.
    #[must_use]
    pub fn from_vars(
        windows: bool,
        vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    ) -> Self {
        let (mut text, mut unreadable) = (HashMap::new(), Vec::new());
        for (name, value) in vars {
            match (name.into_string(), value.into_string()) {
                (Ok(name), Ok(value)) if windows => text.insert(name.to_uppercase(), value),
                (Ok(name), Ok(value)) => text.insert(name, value),
                (Ok(name), Err(_)) => {
                    unreadable.push(if windows { name.to_uppercase() } else { name });
                    None
                }
                (Err(_), _) => None,
            };
        }
        Self(text, unreadable)
    }

    #[must_use]
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self(
            pairs
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            Vec::new(),
        )
    }

    /// Sets `name`, as an assignment to `os.environ` does (the hook exports its options this way).
    pub fn set(&mut self, name: &str, value: &str) {
        self.0.insert(name.to_owned(), value.to_owned());
    }

    /// Every variable, for the helpers that take a plain map (`find_claude`).
    #[must_use]
    pub fn vars(&self) -> &HashMap<String, String> {
        &self.0
    }

    /// Whether `name` is set to a value that is not UTF-8: [`Env::get`] reads it as unset, where Python keeps its bytes.
    #[must_use]
    pub fn is_unreadable(&self, name: &str) -> bool {
        self.1.iter().any(|unreadable| unreadable == name)
    }

    /// `env.get(name)` with an empty value kept: for the rare test that is `is not None` in Python.
    #[must_use]
    pub fn get_exact(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// `env.get(name)` where an empty value counts as unset, as every truthiness test in `config.py` does.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// Which rung of the precedence names the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreSource {
    Root,
    MemStore,
    ConfigFile,
    Default,
}

fn local_app(windows: bool, env: &Env, kind: &str) -> Option<PathBuf> {
    if windows {
        return Some(Path::new(env.get("LOCALAPPDATA")?).join(APP_DIR).join(kind));
    }
    None
}

#[must_use]
pub fn config_dir(env: &Env) -> Option<PathBuf> {
    config_dir_for(cfg!(windows), env)
}

/// `agent-memory` under `XDG_CONFIG_HOME`, else `%LOCALAPPDATA%/agent-memory/config` on Windows, else under
/// `~/.config`; `None` without any.
#[must_use]
pub fn config_dir_for(windows: bool, env: &Env) -> Option<PathBuf> {
    if let Some(base) = env.get("XDG_CONFIG_HOME") {
        return Some(Path::new(base).join(APP_DIR));
    }
    if let Some(local) = local_app(windows, env, "config") {
        return Some(local);
    }
    Some(Path::new(env.get("HOME")?).join(".config").join(APP_DIR))
}

#[must_use]
pub fn data_dir(env: &Env) -> Option<PathBuf> {
    data_dir_for(cfg!(windows), env)
}

/// The machine's data folder: `MEM_DATA`, else `agent-memory` under `XDG_STATE_HOME`, else
/// `%LOCALAPPDATA%/agent-memory/state` on Windows, else under `~/.local/state`; `None` without any.
#[must_use]
pub fn data_dir_for(windows: bool, env: &Env) -> Option<PathBuf> {
    if let Some(path) = env.get("MEM_DATA") {
        return Some(PathBuf::from(path));
    }
    if let Some(base) = env.get("XDG_STATE_HOME") {
        return Some(Path::new(base).join(APP_DIR));
    }
    if let Some(local) = local_app(windows, env, "state") {
        return Some(local);
    }
    Some(
        Path::new(env.get("HOME")?)
            .join(".local")
            .join("state")
            .join(APP_DIR),
    )
}

/// `jobs.state_dir`: the data folder by [`data_dir`]; without `HOME` the home folder comes from the account, not
/// the environment (`Path.home()`). `None` when even the account has none (Python raises there).
#[must_use]
pub fn state_dir(env: &Env) -> Option<PathBuf> {
    state_dir_for(cfg!(windows), env)
}

/// See [`state_dir`].
#[must_use]
pub fn state_dir_for(windows: bool, env: &Env) -> Option<PathBuf> {
    data_dir_for(windows, env).or_else(|| {
        Some(
            account_home(windows, env)?
                .join(".local")
                .join("state")
                .join(APP_DIR),
        )
    })
}

/// `resources.plugin_root`: the plugin folder, first that holds `hooks/`: `MEM_PLUGIN_ROOT`, else the folder the
/// first line of `<state dir>/plugin-root` names; `None` when neither does (or no state folder exists).
#[must_use]
pub fn plugin_root(env: &Env) -> Option<PathBuf> {
    let recorded = || {
        let bytes = std::fs::read(state_dir(env)?.join("plugin-root")).ok()?;
        let line = py::first_line(std::str::from_utf8(&bytes).ok()?);
        (!line.is_empty()).then(|| PathBuf::from(line))
    };
    [env.get("MEM_PLUGIN_ROOT").map(PathBuf::from), recorded()]
        .into_iter()
        .flatten()
        .find(|root| root.join("hooks").is_dir())
}

/// `Path.home()` (`expanduser("~")`): `HOME` when the variable exists, even empty (then `/`, as `posixpath` strips
/// the trailing slashes and falls back to the root), else the account's home; on Windows `USERPROFILE`, else
/// `HOMEDRIVE` + `HOMEPATH`.
pub(crate) fn account_home(windows: bool, env: &Env) -> Option<PathBuf> {
    if windows {
        if let Some(profile) = env.get_exact("USERPROFILE") {
            return Some(PathBuf::from(profile));
        }
        let path = env.get_exact("HOMEPATH")?;
        let drive = env.get_exact("HOMEDRIVE").unwrap_or_default();
        let sep = |c: char| c == '/' || c == '\\';
        // `ntpath.join(drive, path)`: a bare `C:` takes the path as it is (`C:Users\x`), a longer base gets a
        // separator when neither side has one
        let base = if drive.get(1..2) == Some(":") {
            drive.get(2..).unwrap_or_default()
        } else {
            drive
        };
        let joined =
            if base.is_empty() || base.ends_with(sep) || path.is_empty() || path.starts_with(sep) {
                format!("{drive}{path}")
            } else {
                format!("{drive}\\{path}")
            };
        return Some(PathBuf::from(joined));
    }
    let home = match env.get_exact("HOME") {
        Some(home) => home.to_owned(),
        None => std::env::home_dir()?.to_str()?.to_owned(),
    };
    let base = home.trim_end_matches('/');
    Some(PathBuf::from(if base.is_empty() { "/" } else { base }))
}

/// The first line of the config file `name` as `config_lines(env, name)[0]` reads it; `None` when the file is
/// missing, unreadable, not UTF-8 or empty.
fn config_first_line(windows: bool, env: &Env, name: &str) -> Option<String> {
    let bytes = std::fs::read(config_dir_for(windows, env)?.join(name)).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (!text.is_empty()).then(|| py::first_line(&text).to_owned())
}

/// The first line of the config file `name` (`agent-memory/<name>`, as `config_lines(env, name)[0]`), unstripped;
/// `None` when there is no file, folder or line.
#[must_use]
pub fn config_line(env: &Env, name: &str) -> Option<String> {
    config_first_line(cfg!(windows), env, name)
}

/// Where the default store lives (`mem init` creates it there), whether or not it exists.
#[must_use]
pub fn default_store_path_for(windows: bool, env: &Env) -> Option<PathBuf> {
    if let Some(base) = env.get("XDG_DATA_HOME") {
        return Some(Path::new(base).join(APP_DIR).join("store"));
    }
    if let Some(local) = local_app(windows, env, "data") {
        return Some(local.join("store"));
    }
    Some(
        Path::new(env.get("HOME")?)
            .join(".local")
            .join("share")
            .join(APP_DIR)
            .join("store"),
    )
}

/// Whether `path` is a store folder: a directory holding the marker.
#[must_use]
pub fn is_store(path: &Path) -> bool {
    path.is_dir() && path.join(STORE_MARKER).is_file()
}

/// The default store when it holds the marker; a folder without it is not ours to write to.
#[must_use]
pub fn default_store_for(windows: bool, env: &Env) -> Option<PathBuf> {
    let path = default_store_path_for(windows, env)?;
    files::is_file(&path.join(STORE_MARKER)).then_some(path)
}

/// The first line of the `store` config file, stripped; empty when there is no file, folder or line.
#[must_use]
pub fn config_store(windows: bool, env: &Env) -> String {
    config_first_line(windows, env, "store")
        .map(|line| py::strip(&line).to_owned())
        .unwrap_or_default()
}

/// Which rung of the precedence names the store; `None` when none does.
#[must_use]
pub fn store_source_for(windows: bool, arg: Option<&str>, env: &Env) -> Option<StoreSource> {
    if arg.is_some_and(|a| !a.is_empty()) {
        return Some(StoreSource::Root);
    }
    if env.get("MEM_STORE").is_some() {
        return Some(StoreSource::MemStore);
    }
    if !config_store(windows, env).is_empty() {
        return Some(StoreSource::ConfigFile);
    }
    default_store_for(windows, env).map(|_| StoreSource::Default)
}

/// The store folder by the precedence above; a named folder is not checked for existence.
///
/// # Errors
/// [`UnsupportedPath`] when a configured path starts with `~` in a form this port does not expand (`~user`, or `~`
/// without a home variable): Python asks the password database there, and the caller hands the call to it.
pub fn resolve_store(arg: Option<&str>, env: &Env) -> Result<Option<PathBuf>, UnsupportedPath> {
    resolve_store_for(cfg!(windows), arg, env)
}

/// See [`resolve_store`].
///
/// # Errors
/// As [`resolve_store`].
pub fn resolve_store_for(
    windows: bool,
    arg: Option<&str>,
    env: &Env,
) -> Result<Option<PathBuf>, UnsupportedPath> {
    let Some(source) = store_source_for(windows, arg, env) else {
        return Ok(None);
    };
    let raw = match source {
        StoreSource::Default => return Ok(default_store_for(windows, env)),
        StoreSource::Root => arg.unwrap_or_default().to_owned(),
        StoreSource::MemStore => env.get("MEM_STORE").unwrap_or_default().to_owned(),
        StoreSource::ConfigFile => config_store(windows, env),
    };
    expanduser(windows, &raw, env).map(Some)
}

/// A path whose `~` this port does not expand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedPath;

/// `Path(raw).expanduser()` for the forms `~` and `~/rest`, from `HOME` on this platform.
///
/// # Errors
/// [`UnsupportedPath`] for a `~user` form, or when the home is not in the environment.
pub fn expand_user(raw: &str, env: &Env) -> Result<PathBuf, UnsupportedPath> {
    expanduser(cfg!(windows), raw, env)
}

/// `Path(raw).expanduser()` for the forms `~` and `~/rest`, from `HOME` (`USERPROFILE` on Windows, as `ntpath` reads
/// it first).
fn expanduser(windows: bool, raw: &str, env: &Env) -> Result<PathBuf, UnsupportedPath> {
    let Some(rest) = raw.strip_prefix('~') else {
        return Ok(PathBuf::from(raw));
    };
    let separator = |c: char| c == '/' || (windows && c == '\\');
    if !rest.is_empty() && !rest.starts_with(separator) {
        return Err(UnsupportedPath);
    }
    let home = if windows {
        env.get("USERPROFILE")
    } else {
        env.get("HOME")
    }
    .ok_or(UnsupportedPath)?;
    let rest = rest.trim_start_matches(separator);
    let base = home.trim_end_matches(separator);
    Ok(if rest.is_empty() {
        PathBuf::from(if base.is_empty() { "/" } else { base })
    } else if base.is_empty() {
        PathBuf::from(format!("/{rest}")) // a home of `/`, as `posixpath` rstrips it to nothing
    } else {
        Path::new(base).join(rest)
    })
}

/// `time.strftime(format, time.localtime(seconds))`; `None` where Python raises or where the year is beyond what
/// this port formats (a time that is not finite or out of range).
#[must_use]
pub fn local_time(seconds: f64, format: &str) -> Option<String> {
    if !seconds.is_finite() {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a second count; jiff refuses what is out of its range"
    )]
    let stamp = jiff::Timestamp::from_second(seconds.floor() as i64).ok()?;
    let zoned = stamp.to_zoned(jiff::tz::TimeZone::system());
    Some(zoned.strftime(format).to_string())
}

/// `datetime.date.today()` as `YYYY-MM-DD`: the local day, or `MEM_TODAY` when `MEM_TEST_CLOCK=1` pins it (the
/// caller has already sent a pin that is not a day to Python).
#[must_use]
pub fn today(env: &Env) -> String {
    match (env.get("MEM_TEST_CLOCK"), env.get("MEM_TODAY")) {
        // `core/today._day`: an empty `MEM_TODAY` is no pin
        // `date.fromisoformat` also reads the basic and the week spellings: the day is written `YYYY-MM-DD`; the
        // callers have refused a pin that is no day, so the text is only a fallback
        (Some("1"), Some(day)) if !day.is_empty() => {
            py::dates::iso_date(day).unwrap_or_else(|_| day.to_owned())
        }
        _ => jiff::Zoned::now().date().strftime("%Y-%m-%d").to_string(),
    }
}

/// The time zone of the machine (`TZ`, else the system's), in which Python's naive local times are read.
#[must_use]
pub fn local_zone() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::system()
}

/// `time.time()`, or `MEM_TEST_NOW` seconds when `MEM_TEST_CLOCK=1` pins it (a test-only override, like `MEM_TODAY`).
#[must_use]
pub fn now(env: &Env) -> f64 {
    let pinned = env
        .get("MEM_TEST_NOW")
        .filter(|_| env.get("MEM_TEST_CLOCK") == Some("1"))
        .and_then(py::float);
    pinned.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    })
}

/// Whether `text` is a `YYYY-MM-DD` day that exists (year 1 to 9999), the only form `MEM_TODAY` is meant to take.
#[must_use]
pub fn is_day(text: &str) -> bool {
    let shaped = text.split('-').map(str::len).eq([4, 2, 2])
        && text.bytes().all(|b| b == b'-' || b.is_ascii_digit());
    shaped && py::dates::iso_date(text).is_ok()
}

#[cfg(test)]
mod tests;
