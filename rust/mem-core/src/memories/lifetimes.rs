//! The settings files that set lifetimes, read layer by layer (`memories/lifetimes.py::load`,
//! `commands/common.py::lifetimes_for` and `commands/common.py::memory_lifetimes`): the project file of a project
//! memory, the user file, the store marker.
//!
//! Python prints a line on stderr for every problem it finds in a layer (a bad entry, a file it cannot read). The
//! reader prints nothing: it hands each layer's valid entries and whether the layer had a problem, and each caller
//! applies its own policy (`command::lifetimes` refuses the whole load, `search::lifetimes` skips what is bad).

use crate::config::{Env, config_dir};
use crate::memories::{KINDS, Scope};
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::yaml::{Profile, Value, load};
use std::io::ErrorKind;
use std::path::Path;

const MAX_DAYS: i64 = 36_500;
/// `project_file.MAX_BYTES`: a settings file from a cloned repository is not read when larger.
const MAX_BYTES: u64 = 4 * 1024;
pub(in crate::memories) const PROJECT_FILE: &str = "mem-project.yaml";
const USER_FILE: &str = "settings.yaml";
pub(in crate::memories) use crate::config::STORE_MARKER;
/// The default `forget_after` (`lifetimes.DEFAULTS`), shared by the strict and the lenient reader.
pub(in crate::memories) const FORGET_AFTER_DAYS: i64 = 60;
/// The keys besides the kinds (`lifetimes.KEYS`).
const OTHER_KEYS: [&str; 3] = ["unconfirmed", "lapsed", "forget_after"];
const NEEDS_NUMBER: [&str; 2] = ["unconfirmed", "lapsed"];

/// One settings file: its valid entries in file order (`None` days is for ever), and whether Python would print a
/// problem about it.
pub(in crate::memories) struct Layer {
    pub entries: Vec<(&'static str, Option<i64>)>,
    pub problem: bool,
}

impl Layer {
    fn empty() -> Self {
        Self {
            entries: Vec::new(),
            problem: false,
        }
    }

    fn problem() -> Self {
        Self {
            entries: Vec::new(),
            problem: true,
        }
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

/// One entry of the `lifetimes:` mapping, or `None` when it is not valid.
fn entry(key: &Value, value: &Value) -> Option<(&'static str, Option<i64>)> {
    let Value::Str(name) = key else { return None };
    let key = KINDS
        .iter()
        .chain(OTHER_KEYS.iter())
        .find(|known| **known == name)?;
    match value {
        Value::Str(word) if word == "none" && !NEEDS_NUMBER.contains(key) => Some((*key, None)),
        Value::Int(digits) => digits
            .parse::<i64>()
            .ok()
            .filter(|days| (1..=MAX_DAYS).contains(days))
            .map(|days| (*key, Some(days))),
        _ => None,
    }
}

/// `parse`: the entries of the `lifetimes:` mapping of one settings text.
fn parse(text: &str) -> Layer {
    let Ok(doc) = load(text, Profile::Safe) else {
        return Layer::problem();
    };
    let table = match &doc {
        Value::Null => return Layer::empty(),
        Value::Map(_) => lookup(&doc, "lifetimes"),
        _ => return Layer::problem(),
    };
    let pairs = match table {
        None | Some(Value::Null) => return Layer::empty(),
        Some(Value::Map(pairs)) => pairs,
        Some(_) => return Layer::problem(),
    };
    let mut layer = Layer::empty();
    for (key, value) in pairs {
        match entry(key, value) {
            Some(found) => layer.entries.push(found),
            None => layer.problem = true,
        }
    }
    layer
}

fn read_layer(path: &Path) -> Layer {
    match read_small(path) {
        Ok(Some(text)) => parse(&text),
        Ok(None) => Layer::empty(),
        Err(()) => Layer::problem(),
    }
}

/// The layers that apply to a memory of `scope`, highest precedence first (`settings_paths`), each read when
/// reached. `folder` is the memory folder of the current project (read only for a project memory).
pub(in crate::memories) fn layers(
    env: &Env,
    store: Option<&Path>,
    folder: Option<&Path>,
    scope: Scope,
) -> impl DoubleEndedIterator<Item = Layer> {
    let project = (scope == Scope::Project)
        .then(|| folder.map(|f| f.join(PROJECT_FILE)))
        .flatten();
    let user = config_dir(env).map(|base| base.join(USER_FILE));
    let store = store.map(|s| s.join(STORE_MARKER));
    [project, user, store]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .into_iter()
        .map(|path| read_layer(&path))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_settings_text_gives_its_valid_entries_and_flags_every_problem() {
        let good = parse("lifetimes:\n  state: 5\n  pitfall: none\n");
        assert_eq!(good.entries, vec![("state", Some(5)), ("pitfall", None)]);
        assert!(!good.problem);
        let empty = parse("");
        assert_eq!((empty.entries.is_empty(), empty.problem), (true, false));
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
            assert!(parse(bad).problem, "{bad:?}");
        }
    }

    #[test]
    fn a_bad_entry_does_not_hide_the_valid_ones() {
        let layer = parse("lifetimes:\n  bogus: 3\n  forget_after: 9\n");
        assert!(layer.problem);
        assert_eq!(layer.entries, vec![("forget_after", Some(9))]);
    }
}
