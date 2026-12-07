//! The `.hook` record beside a config file the session-start hook writes, as `hooks/hook_record.py`.
//!
//! `<config folder>/<name>.hook` holds what the hook wrote into `<name>`. A file whose content differs from the
//! record (or that has no record) was written by hand and is never overwritten or removed. Failures are ignored: a
//! hook must not disturb the session.

use mem_core::config::{self, Env};
use mem_core::platform::safe_io::{self, SafeIoError};
use std::io::ErrorKind;
use std::path::Path;

/// A config file larger than this is not ours.
const LIMIT: u64 = 1 << 20;

enum Read {
    Missing,
    /// Exists but is too large, not a regular file or unreadable: hand-written as far as the hook can tell.
    Unreadable,
    Bytes(Vec<u8>),
}

fn read(path: &Path) -> Read {
    match safe_io::read_bounded(path, LIMIT, true) {
        Ok(bytes) => Read::Bytes(bytes),
        Err(SafeIoError::Io(error)) if error.kind() == ErrorKind::NotFound => Read::Missing,
        Err(_) => Read::Unreadable,
    }
}

/// Whether the config file `file` is the one its `record` describes.
fn is_ours(file: &Path, record: &Path) -> Option<bool> {
    match read(file) {
        Read::Missing => None,
        Read::Unreadable => Some(false),
        Read::Bytes(current) => Some(matches!(read(record), Read::Bytes(held) if held == current)),
    }
}

/// `sync_option_file`: makes the config file `name` follow the plugin option `value` ("" when it is cleared).
///
/// Cleared: the file goes only when it equals the record; the record always goes. Set: the file and the record are
/// written (`value` and a newline) only when the file is missing or equals the record.
pub(super) fn sync(env: &Env, name: &str, value: &str) {
    let Some(base) = config::config_dir(env) else {
        return;
    };
    let (file, record) = (base.join(name), base.join(format!("{name}.hook")));
    let ours = is_ours(&file, &record);
    if value.is_empty() {
        if ours == Some(true) {
            let _ = std::fs::remove_file(&file);
        }
        let _ = std::fs::remove_file(&record);
    } else if ours != Some(false) {
        let data = format!("{value}\n");
        let _ = write_both(&base, &file, &record, data.as_bytes());
    }
}

fn write_both(base: &Path, file: &Path, record: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(base)?;
    safe_io::replace_file(file, data, None)?;
    safe_io::replace_file(record, data, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A config folder `<tmp>/agent-memory` and its env; the folder itself is not made.
    fn setup() -> (tempfile::TempDir, Env, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let env = Env::from_pairs([("XDG_CONFIG_HOME", tmp.path().to_str().unwrap())]);
        let base = tmp.path().join("agent-memory");
        (tmp, env, base)
    }

    fn files(base: &Path, name: &str) -> (Option<String>, Option<String>) {
        let get = |n: String| fs::read_to_string(base.join(n)).ok();
        (get(name.to_owned()), get(format!("{name}.hook")))
    }

    fn some(text: &str) -> (Option<String>, Option<String>) {
        (Some(text.to_owned()), Some(text.to_owned()))
    }

    #[test]
    fn a_set_option_writes_file_and_record_when_the_file_is_missing() {
        let (_tmp, env, base) = setup();
        sync(&env, "store", "/s");
        assert_eq!(files(&base, "store"), some("/s\n"));
    }

    #[test]
    fn a_set_option_replaces_a_file_that_equals_its_record() {
        let (_tmp, env, base) = setup();
        sync(&env, "store", "/old");
        sync(&env, "store", "/new");
        assert_eq!(files(&base, "store"), some("/new\n"));
    }

    #[test]
    fn a_hand_written_file_is_kept_when_set() {
        let (_tmp, env, base) = setup();
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("store"), "mine\n").unwrap();
        sync(&env, "store", "/s");
        assert_eq!(files(&base, "store"), (Some("mine\n".to_owned()), None));
        fs::write(base.join("store.hook"), "other\n").unwrap();
        sync(&env, "store", "/s");
        assert_eq!(
            files(&base, "store"),
            (Some("mine\n".to_owned()), Some("other\n".to_owned()))
        );
    }

    #[test]
    fn a_cleared_option_removes_file_and_record_when_the_file_is_ours() {
        let (_tmp, env, base) = setup();
        sync(&env, "store", "/s");
        sync(&env, "store", "");
        assert_eq!(files(&base, "store"), (None, None));
    }

    #[test]
    fn a_cleared_option_keeps_a_hand_written_file_but_drops_the_record() {
        let (_tmp, env, base) = setup();
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("store"), "mine\n").unwrap();
        fs::write(base.join("store.hook"), "other\n").unwrap();
        sync(&env, "store", "");
        assert_eq!(files(&base, "store"), (Some("mine\n".to_owned()), None));
    }

    #[test]
    fn a_cleared_option_with_nothing_there_makes_nothing() {
        let (_tmp, env, base) = setup();
        sync(&env, "store", "");
        assert!(!base.exists());
    }
}
