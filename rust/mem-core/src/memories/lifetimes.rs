//! The settings files that set lifetimes, read layer by layer (`memories/lifetimes.py::load`,
//! `commands/common.py::lifetimes_for` and `commands/common.py::memory_lifetimes`): the project file of a project
//! memory, the user file, the store marker.
//!
//! Python prints a line on stderr for every problem it finds in a layer (a bad entry, a file it cannot read). The
//! reader prints nothing: it hands each layer's valid entries and its problems, and each caller applies its own
//! policy (`command::lifetimes` refuses the whole load, `search::lifetimes` skips what is bad, `lifetimes_report`
//! words the problems as Python does).

use crate::config::{Env, config_dir};
use crate::memories::{KINDS, Scope};
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::yaml::python::str_of;
use crate::yaml::{Profile, Value, load, pyyaml_load_error};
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
/// `lifetimes.LAPSED_DAYS`.
const LAPSED_DAYS: i64 = 60;
/// `model.UNCONFIRMED_DAYS`.
const UNCONFIRMED_DAYS: i64 = 30;
/// The keys besides the kinds (`lifetimes.KEYS`).
const OTHER_KEYS: [&str; 3] = ["unconfirmed", "lapsed", "forget_after"];
const NEEDS_NUMBER: [&str; 2] = ["unconfirmed", "lapsed"];

/// The built-in days of a key (`lifetimes.BUILTIN`); `None` is for ever.
pub(in crate::memories) fn builtin(key: &str) -> Option<i64> {
    match key {
        "finding" => Some(90),
        "state" => Some(30),
        "unconfirmed" => Some(UNCONFIRMED_DAYS),
        "lapsed" => Some(LAPSED_DAYS),
        "forget_after" => Some(FORGET_AFTER_DAYS),
        _ => None,
    }
}

/// `lifetimes.KEYS`: the kinds, then the other keys.
pub(in crate::memories) fn keys() -> impl Iterator<Item = &'static str> {
    KINDS.iter().chain(OTHER_KEYS.iter()).copied()
}

/// One settings file: its name (`str(path)`), its valid entries in file order (`None` days is for ever), and
/// the problems Python would print about it.
pub(in crate::memories) struct Layer {
    pub name: String,
    pub entries: Vec<(&'static str, Option<i64>)>,
    /// `read_small_file`'s problem: the file could not be read.
    pub read_problem: Option<String>,
    /// The problems of its content, in the order `parse` finds them.
    pub problems: Vec<String>,
    /// A problem whose text names a Python exception this port cannot name (a YAML error, an I/O error), or a
    /// name that is not text: the layer has a problem, but only Python can word it.
    pub unworded: bool,
}

impl Layer {
    fn empty(name: String) -> Self {
        Self {
            name,
            entries: Vec::new(),
            read_problem: None,
            problems: Vec::new(),
            unworded: false,
        }
    }

    fn unworded(name: String) -> Self {
        Self {
            unworded: true,
            ..Self::empty(name)
        }
    }

    /// Whether Python would print any problem about this layer.
    #[cfg(test)]
    pub(in crate::memories) fn problem(&self) -> bool {
        self.unworded || self.read_problem.is_some() || !self.problems.is_empty()
    }
}

fn lookup<'a>(map: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Map(pairs) = map else { return None };
    pairs
        .iter()
        .find_map(|(k, v)| matches!(k, Value::Str(name) if name == key).then_some(v))
}

/// What `read_small_file` found.
enum Read {
    Text(String),
    Missing,
    /// The problem text, `None` where it names a Python exception this port cannot name.
    Problem(Option<&'static str>),
}

/// `read_small_file`: the text of a settings file. The problem is the tail of Python's line (after `{path}: `).
fn read_small(path: &Path) -> Read {
    match read_bounded(path, MAX_BYTES, false) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Read::Text(text),
            Err(_) => Read::Problem(Some("unreadable (UnicodeDecodeError)")),
        },
        Err(SafeIoError::Io(e)) if e.kind() == ErrorKind::NotFound => Read::Missing,
        Err(SafeIoError::Unsafe(_)) => Read::Problem(Some("not a regular file, not read")),
        Err(SafeIoError::TooLarge(_)) => Read::Problem(Some("larger than 4 KiB, not read")),
        Err(SafeIoError::Io(_)) => Read::Problem(None),
    }
}

/// `_entry`: one entry of the `lifetimes:` mapping, or why it is not valid.
fn entry(key: &str, value: &Value) -> Result<(&'static str, Option<i64>), String> {
    let range = format!("must be a whole number of days from 1 to {MAX_DAYS}, or none");
    let Some(key) = keys().find(|known| *known == key) else {
        return Err("unknown key".to_owned());
    };
    match value {
        Value::Str(word) if word == "none" => {
            if NEEDS_NUMBER.contains(&key) {
                Err("needs a number of days".to_owned())
            } else {
                Ok((key, None))
            }
        }
        Value::Int(digits) => digits
            .parse::<i64>()
            .ok()
            .filter(|days| (1..=MAX_DAYS).contains(days))
            .map(|days| (key, Some(days)))
            .ok_or(range),
        _ => Err(range),
    }
}

/// `parse`: the entries of the `lifetimes:` mapping of one settings text, and a problem for each thing skipped.
fn parse(text: &str, name: String) -> Layer {
    let doc = match load(text, Profile::Safe) {
        Ok(doc) => doc,
        Err(error) => {
            let class = match pyyaml_load_error(text) {
                Some((class, _)) => class,
                // PyYAML cannot build a mapping with a list or a mapping for a key
                None if error.to_string() == "found unhashable key" => "ConstructorError",
                None => return Layer::unworded(name),
            };
            return Layer {
                problems: vec![format!("{name}: not valid YAML ({class})")],
                ..Layer::empty(name)
            };
        }
    };
    let mut layer = Layer::empty(name);
    let table = match &doc {
        Value::Null => return layer,
        Value::Map(_) => lookup(&doc, "lifetimes"),
        _ => {
            layer.problems = vec![format!("{}: the document must be a mapping", layer.name)];
            return layer;
        }
    };
    let pairs = match table {
        None | Some(Value::Null) => return layer,
        Some(Value::Map(pairs)) => pairs,
        Some(_) => {
            layer.problems = vec![format!("{}: `lifetimes` must be a mapping", layer.name)];
            return layer;
        }
    };
    for (key, value) in pairs {
        let key = match key {
            Value::Str(key) => key.clone(),
            // a key that is not text is no known key (the text of `str(key)` is never a key's name)
            Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Date(_) => {
                str_of(key)
            }
            _ => {
                layer.unworded = true;
                continue;
            }
        };
        match entry(&key, value) {
            Ok(found) => layer.entries.push(found),
            Err(why) => layer
                .problems
                .push(format!("{}: lifetimes.{key}: {why}", layer.name)),
        }
    }
    layer
}

/// `str(path)` of the `Path` Python holds: on Windows `/` is a separator that `WindowsPath` prints as `\`.
/// `None` where the path is not text.
pub(in crate::memories) fn path_text(windows: bool, path: &Path) -> Option<String> {
    let text = path.to_str()?;
    Some(if windows {
        text.replace('/', "\\")
    } else {
        text.to_owned()
    })
}

fn read_layer(path: &Path) -> Layer {
    let Some(name) = path_text(cfg!(windows), path) else {
        return Layer::unworded(path.to_string_lossy().into_owned());
    };
    match read_small(path) {
        Read::Text(text) => {
            // libyaml reads CRLF and a lone CR as the line break LF
            parse(&text.replace("\r\n", "\n").replace('\r', "\n"), name)
        }
        Read::Missing => Layer::empty(name),
        Read::Problem(Some(why)) => Layer {
            read_problem: Some(format!("{name}: {why}")),
            ..Layer::empty(name)
        },
        Read::Problem(None) => Layer::unworded(name),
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

/// One key of the merged table: its days (`None` is for ever) and the file it comes from.
pub(in crate::memories) struct Row {
    pub key: &'static str,
    pub days: Option<i64>,
    pub source: String,
}

/// The built-in table overridden by `layers` (highest precedence first), applied from the lowest, each row
/// naming the file its value comes from (`lifetimes.merged`).
pub(in crate::memories) fn merged(layers: &[Layer]) -> Vec<Row> {
    let mut rows: Vec<Row> = keys()
        .map(|key| Row {
            key,
            days: builtin(key),
            source: "built-in".to_owned(),
        })
        .collect();
    for layer in layers.iter().rev() {
        for (key, days) in &layer.entries {
            if let Some(row) = rows.iter_mut().find(|row| row.key == *key) {
                row.days = *days;
                row.source.clone_from(&layer.name);
            }
        }
    }
    rows
}

/// The row of `merged` that sets `forget_after` below `lapsed` (a problem Python reports), with `lapsed`.
pub(in crate::memories) fn forget_below_lapsed(rows: &[Row]) -> Option<(&Row, i64)> {
    let of = |key: &str| rows.iter().find(|row| row.key == key);
    let (forget, lapsed) = (of("forget_after")?, of("lapsed")?.days?);
    forget
        .days
        .filter(|days| *days < lapsed)
        .map(|_| (forget, lapsed))
}

/// `lifetimes.load`'s `problems`, in Python's order: the files that could not be read (highest layer first), what
/// each layer holds from the lowest, then the forget-after check. `rows` is `merged(layers)`.
pub(in crate::memories) fn problems(layers: &[Layer], rows: &[Row]) -> Vec<String> {
    let mut problems: Vec<String> = layers
        .iter()
        .filter_map(|layer| layer.read_problem.clone())
        .collect();
    for layer in layers.iter().rev() {
        problems.extend(layer.problems.iter().cloned());
    }
    if let Some((forget, lapsed)) = forget_below_lapsed(rows) {
        let (days, source) = (forget.days.unwrap_or_default(), &forget.source);
        problems.push(format!(
            "{source}: forget_after ({days}) is below lapsed ({lapsed}): capture and corroboration still read \
             memories that search treats as forgotten"
        ));
    }
    problems
}

/// The `lapsed` lifetime in force for a memory of `scope` (`lifetimes.load_background(...).of("lapsed") or 0`).
pub(crate) fn lapsed_days(
    env: &Env,
    store: Option<&Path>,
    folder: Option<&Path>,
    scope: Scope,
) -> i64 {
    let layers: Vec<_> = layers(env, store, folder, scope).collect();
    merged(&layers)
        .iter()
        .find(|row| row.key == "lapsed")
        .and_then(|row| row.days)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_path_prints_as_python_prints_it_on_each_platform() {
        let path = std::path::Path::new("W/home/store\\mem-store.yaml");
        assert_eq!(
            super::path_text(true, path).as_deref(),
            Some("W\\home\\store\\mem-store.yaml")
        );
        assert_eq!(
            super::path_text(false, path).as_deref(),
            Some("W/home/store\\mem-store.yaml")
        );
    }

    use super::{builtin, keys, parse};

    fn parsed(text: &str) -> super::Layer {
        parse(text, "f".to_owned())
    }

    #[test]
    fn a_settings_text_gives_its_valid_entries_and_flags_every_problem() {
        let good = parsed("lifetimes:\n  state: 5\n  pitfall: none\n");
        assert_eq!(good.entries, vec![("state", Some(5)), ("pitfall", None)]);
        assert!(!good.problem());
        let empty = parsed("");
        assert_eq!((empty.entries.is_empty(), empty.problem()), (true, false));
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
            assert!(parsed(bad).problem(), "{bad:?}");
        }
    }

    #[test]
    fn a_list_for_a_key_is_one_constructor_error_and_no_entry() {
        let layer = parsed("lifetimes:\n  state: 3\n  ? [a]\n  : 3\n");
        assert!(layer.entries.is_empty() && !layer.unworded);
        assert_eq!(layer.problems, ["f: not valid YAML (ConstructorError)"]);
    }

    #[test]
    fn a_bad_entry_does_not_hide_the_valid_ones() {
        let layer = parsed("lifetimes:\n  bogus: 3\n  forget_after: 9\n");
        assert!(layer.problem());
        assert_eq!(layer.entries, vec![("forget_after", Some(9))]);
    }

    #[test]
    fn the_problems_are_worded_as_python_words_them() {
        let range = "must be a whole number of days from 1 to 36500, or none";
        let layer = parsed(
            "lifetimes:\n  bogus: 3\n  state: 0\n  lapsed: none\n  finding: 1.5\n  pitfall: \"none\"\n",
        );
        assert_eq!(
            layer.problems,
            vec![
                "f: lifetimes.bogus: unknown key".to_owned(),
                format!("f: lifetimes.state: {range}"),
                "f: lifetimes.lapsed: needs a number of days".to_owned(),
                format!("f: lifetimes.finding: {range}"),
            ]
        );
        assert_eq!(layer.entries, vec![("pitfall", None)]);
        assert!(!layer.unworded);
        assert_eq!(
            parsed("- a\n").problems,
            vec!["f: the document must be a mapping".to_owned()]
        );
        assert_eq!(
            parsed("lifetimes: 4\n").problems,
            vec!["f: `lifetimes` must be a mapping".to_owned()]
        );
    }

    #[test]
    fn what_only_python_can_word_is_marked() {
        // a key that is a list or a map, and a YAML error libyaml does not vouch for (an anchor before it)
        assert!(parsed("a: &x 1\nb: [\n").unworded);
    }

    #[test]
    fn a_yaml_error_and_a_key_that_is_not_text_are_worded_as_python_words_them() {
        assert_eq!(
            parsed("lifetimes: {state: 3\n").problems,
            vec!["f: not valid YAML (ParserError)".to_owned()]
        );
        assert_eq!(
            parsed("lifetimes:\n  1: 3\n  null: 2\n  false: 1\n  2.5: 1\n  2026-12-01: 1\n")
                .problems,
            [
                "f: lifetimes.1: unknown key",
                "f: lifetimes.None: unknown key",
                "f: lifetimes.False: unknown key",
                "f: lifetimes.2.5: unknown key",
                "f: lifetimes.2026-12-01: unknown key",
            ]
        );
    }

    #[test]
    fn the_built_in_table_has_every_key() {
        let days: Vec<_> = keys().map(builtin).collect();
        assert_eq!(days.len(), 7 + 3);
        assert_eq!(builtin("finding"), Some(90));
        assert_eq!(builtin("lapsed"), Some(60));
        assert_eq!(builtin("pitfall"), None);
    }
}
