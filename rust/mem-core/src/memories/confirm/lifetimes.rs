//! The lifetimes in force for a write (`memories/lifetimes.py::load`, `commands/common.py::lifetimes_for`): the
//! built-in table, overridden per key by the store, the user and the project settings.
//!
//! Python prints a line on stderr for every problem it finds (a bad entry, a file it cannot read); this port reads
//! the same files and answers `None` as soon as one thing would be a problem, so that the command goes to Python
//! before it has written anything.

use crate::config::{Env, config_dir};
use crate::memories::{KINDS, Scope};
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::yaml::{Profile, Value, load};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::Path;

const MAX_DAYS: i64 = 36_500;
/// `project_file.MAX_BYTES`.
const MAX_BYTES: u64 = 4 * 1024;
const PROJECT_FILE: &str = "mem-project.yaml";
const USER_FILE: &str = "settings.yaml";
const STORE_MARKER: &str = "mem-store.yaml";
/// The keys besides the kinds (`lifetimes.KEYS`).
const OTHER_KEYS: [&str; 3] = ["unconfirmed", "lapsed", "forget_after"];
const NEEDS_NUMBER: [&str; 2] = ["unconfirmed", "lapsed"];

/// The days of each key; `None` is for ever.
pub(in crate::memories) struct Lifetimes {
    days: HashMap<&'static str, Option<i64>>,
}

impl Lifetimes {
    fn builtin() -> Self {
        let mut days: HashMap<&'static str, Option<i64>> =
            KINDS.iter().map(|kind| (*kind, None)).collect();
        days.insert("finding", Some(90));
        days.insert("state", Some(30));
        days.insert("unconfirmed", Some(30));
        days.insert("lapsed", Some(60));
        days.insert("forget_after", Some(60));
        Self { days }
    }

    /// `Lifetimes.of(kind)`.
    pub(in crate::memories) fn of(&self, key: &str) -> Option<i64> {
        self.days.get(key).copied().flatten()
    }
}

fn lookup<'a>(map: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Map(pairs) = map else { return None };
    pairs
        .iter()
        .find_map(|(k, v)| matches!(k, Value::Str(name) if name == key).then_some(v))
}

/// `read_small_file`: the text of a settings file; `Ok(None)` when it is missing, `Err` for what Python reports
/// as a problem (not a regular file, too large, unreadable, not UTF-8).
fn read_small(path: &Path) -> Result<Option<String>, ()> {
    match read_bounded(path, MAX_BYTES, false) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| ()),
        Err(SafeIoError::Io(e)) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// `parse`: the valid entries of the `lifetimes:` mapping of one settings text; `Err` for a problem of any kind.
fn parse(text: &str) -> Result<Vec<(&'static str, Option<i64>)>, ()> {
    let doc = load(text, Profile::Safe).map_err(|_| ())?;
    let table = match &doc {
        Value::Null => return Ok(Vec::new()),
        Value::Map(_) => lookup(&doc, "lifetimes"),
        _ => return Err(()),
    };
    let pairs = match table {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Map(pairs)) => pairs,
        Some(_) => return Err(()),
    };
    let mut found = Vec::new();
    for (key, value) in pairs {
        let Value::Str(name) = key else {
            return Err(());
        };
        let key = KINDS
            .iter()
            .chain(OTHER_KEYS.iter())
            .find(|known| **known == name)
            .ok_or(())?;
        match value {
            Value::Str(word) if word == "none" && !NEEDS_NUMBER.contains(key) => {
                found.push((*key, None));
            }
            Value::Int(digits) => {
                let days = digits
                    .parse::<i64>()
                    .ok()
                    .filter(|days| (1..=MAX_DAYS).contains(days))
                    .ok_or(())?;
                found.push((*key, Some(days)));
            }
            _ => return Err(()),
        }
    }
    Ok(found)
}

/// The effective lifetimes of a memory of `scope`, or `None` when Python would print a problem about them.
/// `folder` is the memory folder of the current project (read only for a project memory).
pub(in crate::memories) fn load_for(
    env: &Env,
    store: Option<&Path>,
    folder: Option<&Path>,
    scope: Scope,
) -> Option<Lifetimes> {
    // highest precedence first, as `settings_paths`
    let project = (scope == Scope::Project)
        .then(|| folder.map(|f| f.join(PROJECT_FILE)))
        .flatten();
    let user = config_dir(env).map(|base| base.join(USER_FILE));
    let store = store.map(|s| s.join(STORE_MARKER));
    let layers: Vec<_> = [project, user, store].into_iter().flatten().collect();
    let mut lifetimes = Lifetimes::builtin();
    for path in layers.iter().rev() {
        if let Some(text) = read_small(path).ok()? {
            for (key, days) in parse(&text).ok()? {
                lifetimes.days.insert(key, days);
            }
        }
    }
    let (forget, lapsed) = (lifetimes.of("forget_after"), lifetimes.of("lapsed"));
    match (forget, lapsed) {
        (Some(forget), Some(lapsed)) if forget < lapsed => None,
        _ => Some(lifetimes),
    }
}

#[cfg(test)]
mod tests {
    use super::{load_for, parse};
    use crate::config::Env;
    use crate::memories::Scope;

    #[test]
    fn a_settings_text_is_read_or_refused_whole() {
        assert_eq!(
            parse("lifetimes:\n  state: 5\n  pitfall: none\n").expect("valid"),
            vec![("state", Some(5)), ("pitfall", None)]
        );
        assert_eq!(parse("").expect("empty"), vec![]);
        for bad in [
            "lifetimes:\n  state: 0\n",
            "lifetimes:\n  state: 36501\n",
            "lifetimes:\n  state: true\n",
            "lifetimes:\n  lapsed: none\n",
            "lifetimes:\n  bogus: 3\n",
            "lifetimes: [1]\n",
            "- a\n",
            "lifetimes: {state: 3\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn layers_override_the_table_and_a_forget_below_lapsed_is_a_problem() {
        let folder = tempfile::tempdir().expect("tempdir");
        let store = tempfile::tempdir().expect("tempdir");
        let env = Env::from_pairs([("XDG_CONFIG_HOME", folder.path().to_str().expect("utf-8"))]);
        let base = load_for(&env, None, None, Scope::Global).expect("built-in");
        assert_eq!((base.of("finding"), base.of("lesson")), (Some(90), None));
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\n  finding: 10\n",
        )
        .expect("written");
        let set = load_for(&env, Some(store.path()), None, Scope::Global).expect("valid");
        assert_eq!(set.of("finding"), Some(10));
        std::fs::write(
            store.path().join("mem-store.yaml"),
            "lifetimes:\n  forget_after: 5\n",
        )
        .expect("written");
        assert!(load_for(&env, Some(store.path()), None, Scope::Global).is_none());
    }
}
