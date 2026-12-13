//! The login a Codex run may refresh (`runner.sync_auth`, `drop_codex_home`): the run's `codex-home` holds a link to
//! the real `auth.json`; a regular, newer file of the same account that Codex left there replaces the real one, and
//! the folder is removed so no credential copy outlives the run.

use super::Env;
use super::session::home;
use crate::platform::{files, text_mode};
use crate::py;
use serde_json::Value;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

const REMOVE_TRIES: u32 = 5;
const REMOVE_DELAY: Duration = Duration::from_millis(200);

/// `_real_codex_home`: `CODEX_HOME`, else `~/.codex`.
#[must_use]
pub(super) fn real_home(env: &Env) -> PathBuf {
    match env.get("CODEX_HOME").filter(|v| !v.is_empty()) {
        Some(set) => PathBuf::from(set),
        None => home(env).join(".codex"),
    }
}

/// The link to the real login; where the system refuses links (Windows without the privilege) a private copy.
///
/// # Errors
/// The link error on any system but Windows, the copy error there.
pub(super) fn link_or_copy(real: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(real, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(real, link);
    match made {
        Err(_) if cfg!(windows) => copy_private(real, link),
        other => other,
    }
}

fn copy_private(source: &Path, target: &Path) -> io::Result<()> {
    let bytes = fs::read(source)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(target)?.write_all(&bytes)
}

/// `_tokens`: the `tokens` object of an `auth.json`, or none.
fn tokens(auth: &Value) -> Option<&serde_json::Map<String, Value>> {
    auth.get("tokens")?.as_object()
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Python's `==` for two JSON values (`True == 1`, `1 == 1.0`).
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    let number = |value: Option<&Value>| match value {
        Some(Value::Bool(flag)) => Some(f64::from(u8::from(*flag))),
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    };
    match (number(a), number(b)) {
        (Some(x), Some(y)) => (x - y).abs() == 0.0,
        (None, None) => a.or(Some(&Value::Null)) == b.or(Some(&Value::Null)),
        _ => false,
    }
}

/// One field of a `tokens` object.
fn field<'a>(t: Option<&'a serde_json::Map<String, Value>>, name: &str) -> Option<&'a Value> {
    t.and_then(|t| t.get(name))
}

/// `_same_account`; any unreadable input is "no".
fn same_account(content: &str, real: &Path) -> bool {
    let load = |text: &str| py::json::parse(text).ok().flatten();
    let (Some(fresh), Some(real_text)) = (load(content), fs::read(real).ok()) else {
        return false;
    };
    let Some(real_json) = String::from_utf8(real_text)
        .ok()
        .map(|text| py::universal_newlines(&text))
        .and_then(|text| load(&text))
    else {
        return false;
    };
    let (fresh, real_json) = (tokens(&fresh), tokens(&real_json));
    truthy(field(real_json, "account_id"))
        && same(field(fresh, "account_id"), field(real_json, "account_id"))
        && truthy(field(fresh, "access_token"))
        && truthy(field(fresh, "refresh_token"))
}

/// `sync_auth`: true when a refreshed login replaced the real `auth.json`.
#[must_use]
pub fn sync_auth(env: &Env, run_dir: &Path) -> bool {
    let fresh = run_dir.join("codex-home").join("auth.json");
    let real = real_home(env).join("auth.json");
    let is_link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|info| info.is_symlink());
    if is_link(&fresh) || !fresh.is_file() || is_link(&real) {
        return false;
    }
    let newer = || -> Option<bool> {
        Some(fresh.metadata().ok()?.modified().ok()? > real.metadata().ok()?.modified().ok()?)
    };
    if real.exists() && newer() != Some(true) {
        return false;
    }
    let Some(content) = fs::read(&fresh)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|text| py::universal_newlines(&text))
    else {
        return false;
    };
    if !same_account(&content, &real) {
        return false;
    }
    let Some(parent) = real.parent() else {
        return false;
    };
    let Ok(staged) = tempfile::Builder::new()
        .prefix(".auth-")
        .tempfile_in(parent)
    else {
        return false;
    };
    let Ok((mut file, tmp)) = staged.keep() else {
        return false;
    };
    let written = file.write_all(content.as_bytes());
    drop(file);
    if written.is_err() || files::replace(&tmp, &real).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

/// `drop_codex_home`: remove the run's `codex-home`, except a refreshed token that could not be synced because the
/// real `auth.json` is a link (deleting it would lose that token).
pub fn drop_codex_home(env: &Env, run_dir: &Path) {
    let home = run_dir.join("codex-home");
    let fresh = home.join("auth.json");
    let real = real_home(env).join("auth.json");
    let is_link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|info| info.is_symlink());
    let keep = || -> io::Result<bool> {
        Ok(fresh.is_file()
            && !is_link(&fresh)
            && is_link(&real)
            && fs::read(&fresh)? != fs::read(&real)?)
    };
    if keep().unwrap_or(false) {
        return;
    }
    remove_tree(&home);
}

/// `_remove_tree`: tried a bounded number of times, then one line on stderr: a credential copy that stays must show.
fn remove_tree(home: &Path) {
    for attempt in 0..REMOVE_TRIES {
        match fs::remove_dir_all(home) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) if attempt + 1 == REMOVE_TRIES => {
                text_mode::write_stderr(&format!(
                    "mem: could not remove {} (a credential copy may remain): {}\n",
                    home.display(),
                    crate::files::io_error(home, &error).message
                ));
            }
            Err(_) => sleep(REMOVE_DELAY),
            Ok(()) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    const LOGIN: &str = r#"{"tokens":{"account_id":"a","access_token":"x","refresh_token":"y"}}"#;

    #[cfg(unix)]
    #[test]
    fn a_refreshed_login_of_the_same_account_replaces_the_real_one_and_the_copy_goes() {
        let temp = tempfile::tempdir().unwrap();
        let env: Env = [(
            "CODEX_HOME".to_owned(),
            temp.path().join("real").to_string_lossy().into_owned(),
        )]
        .into();
        let run = temp.path().join("run");
        write(
            &temp.path().join("real/auth.json"),
            r#"{"tokens":{"account_id":"a","access_token":"old"}}"#,
        );
        std::thread::sleep(Duration::from_millis(20));
        write(&run.join("codex-home/auth.json"), LOGIN);
        assert!(sync_auth(&env, &run));
        assert_eq!(
            fs::read_to_string(temp.path().join("real/auth.json")).unwrap(),
            LOGIN
        );
        drop_codex_home(&env, &run);
        assert!(!run.join("codex-home").exists());
    }

    #[test]
    fn another_account_is_never_synced() {
        let temp = tempfile::tempdir().unwrap();
        let env: Env = [(
            "CODEX_HOME".to_owned(),
            temp.path().join("real").to_string_lossy().into_owned(),
        )]
        .into();
        let run = temp.path().join("run");
        write(
            &temp.path().join("real/auth.json"),
            r#"{"tokens":{"account_id":"b"}}"#,
        );
        std::thread::sleep(Duration::from_millis(20));
        write(&run.join("codex-home/auth.json"), LOGIN);
        assert!(!sync_auth(&env, &run));
    }
}
