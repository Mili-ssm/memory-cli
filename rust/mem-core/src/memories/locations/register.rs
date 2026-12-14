//! The registry entry a session start refreshes (`memories/locations.py::register_project`, called through
//! `commands/memory/shared.py::register_project`).
//!
//! Python rewrites `projects.json` on every start: the project's `seen` date becomes today, the file is replaced
//! whole with `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"`. Session start never writes: it builds the bytes
//! Python would write (entries and keys in the order the file holds them) and compares them with the file. Equal
//! bytes mean Python's write changes nothing, so the start goes on; any difference (a new project, an older `seen`
//! date, a file written some other way) is [`Unsupported`] and the command goes to Python, which writes.
//!
//! A registry Python cannot read (`read_registry` raises `ValueError`, which `register_project` swallows) is not
//! written either, so there is nothing to defer.

use crate::config::{Env, data_dir};
use crate::files::resolve;
use crate::memories::Unsupported;
use crate::py::json;
use crate::py::repr::repr_float;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const REGISTRY_FILE: &str = "projects.json";

/// A value of an entry this port can write back byte for byte.
enum Scalar {
    Text(String),
    Null,
    Bool(bool),
    Int(String),
    /// A float, as `repr(float)` words it.
    Float(String),
}

/// Beyond this a JSON integer is read as a float by `serde_json` and as an `int` by Python.
const EXACT_INTEGERS: f64 = 9_223_372_036_854_775_808.0;

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reads;
        impl Visitor<'_> for Reads {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a text, a boolean, a number or null")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Scalar, E> {
                Ok(Scalar::Text(v.to_owned()))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Scalar, E> {
                Ok(Scalar::Null)
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Scalar, E> {
                Ok(Scalar::Bool(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Scalar, E> {
                Ok(Scalar::Int(v.to_string()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Scalar, E> {
                Ok(Scalar::Int(v.to_string()))
            }
            /// A float literal. Not taken: `-0` (an `int` for Python, a float here) and a magnitude where an
            /// integer literal too wide for 64 bits would also arrive (Python keeps it an `int`).
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Scalar, E> {
                if !v.is_finite() || v.abs() >= EXACT_INTEGERS || (v == 0.0 && v.is_sign_negative())
                {
                    return Err(E::custom("a number this port may read differently"));
                }
                Ok(Scalar::Float(repr_float(v)))
            }
        }
        deserializer.deserialize_any(Reads)
    }
}

/// A mapping in file order; a repeated key is refused (Python keeps the first place and the last value).
struct Ordered<V>(Vec<(String, V)>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Ordered<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reads<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for Reads<V> {
            type Value = Ordered<V>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a mapping")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Ordered<V>, A::Error> {
                let mut found: Vec<(String, V)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, V>()? {
                    if found.iter().any(|(known, _)| *known == key) {
                        return Err(de::Error::custom("a repeated key"));
                    }
                    found.push((key, value));
                }
                Ok(Ordered(found))
            }
        }
        deserializer.deserialize_map(Reads(std::marker::PhantomData))
    }
}

/// `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"` for a registry of scalar-valued entries.
fn dump(registry: &[(String, Vec<(String, Scalar)>)]) -> String {
    if registry.is_empty() {
        return "{}\n".to_owned();
    }
    let mut out = String::from("{\n");
    for (at, (name, entry)) in registry.iter().enumerate() {
        out.push_str("  ");
        json::write_string(&mut out, name, json::Mode::Utf8);
        out.push_str(": {\n");
        for (inner, (key, value)) in entry.iter().enumerate() {
            out.push_str("    ");
            json::write_string(&mut out, key, json::Mode::Utf8);
            out.push_str(": ");
            match value {
                Scalar::Text(v) => json::write_string(&mut out, v, json::Mode::Utf8),
                Scalar::Null => out.push_str("null"),
                Scalar::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
                Scalar::Int(v) | Scalar::Float(v) => out.push_str(v),
            }
            out.push_str(if inner + 1 < entry.len() { ",\n" } else { "\n" });
        }
        out.push_str(if at + 1 < registry.len() {
            "  },\n"
        } else {
            "  }\n"
        });
    }
    out.push_str("}\n");
    out
}

/// Whether `read_registry` accepts the value: a mapping of mappings, each with a text `path`.
fn usable(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.values().all(|v| {
            v.as_object()
                .is_some_and(|e| e.get("path").is_some_and(Value::is_string))
        })
    })
}

/// What `register_project` writes: the file and the bytes, and whether they differ from what the file holds.
pub struct Planned {
    data: PathBuf,
    bytes: String,
    changes: bool,
}

impl Planned {
    /// Whether the write would change `projects.json` (a new project, an older `seen` date, another layout).
    #[must_use]
    pub fn changes(&self) -> bool {
        self.changes
    }
}

/// `_registry_name` for a project the registry does not hold: the folder's name, `-2`, `-3` ... when taken.
fn free_name(registry: &[(String, Vec<(String, Scalar)>)], path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "project".to_owned());
    let taken = |name: &str| registry.iter().any(|(held, _)| held == name);
    let mut name = base.clone();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// The registry as the file holds it: where, as which text, and its entries in file order.
struct Loaded {
    data: PathBuf,
    path: String,
    current: Option<String>,
    registry: Vec<(String, Vec<(String, Scalar)>)>,
}

/// Reads the registry. `None` when Python reads nothing it writes back (no data folder, a registry it cannot read,
/// which `register_project` swallows).
fn load(env: &Env, project: &Path) -> Result<Option<Loaded>, Unsupported> {
    let Some(data) = data_dir(env) else {
        return Ok(None);
    };
    let path = resolve(project);
    let path = path
        .to_str()
        .ok_or_else(|| Unsupported::new("a project path that is not UTF-8"))?
        .to_owned();
    let current = match std::fs::read(data.join(REGISTRY_FILE)) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(file) => Some(file),
            Err(_) => return Ok(None),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(_) => return Ok(None), // `read_registry` raises: nothing is written
    };
    let mut registry: Vec<(String, Vec<(String, Scalar)>)> = Vec::new();
    if let Some(file) = &current {
        match json::parse(file) {
            Err(json::OnlyPython) => {
                return Err(Unsupported::new("a registry only Python's json reads"));
            }
            Ok(Some(value)) if usable(&value) => {}
            Ok(_) => return Ok(None),
        }
        let Ok(Ordered(parsed)) = serde_json::from_str::<Ordered<Ordered<Scalar>>>(file) else {
            return Err(Unsupported::new(
                "a registry entry this port does not write back",
            ));
        };
        registry = parsed
            .into_iter()
            .map(|(name, Ordered(entry))| (name, entry))
            .collect();
    }
    Ok(Some(Loaded {
        data,
        path,
        current,
        registry,
    }))
}

impl Loaded {
    fn held(&self) -> Option<usize> {
        self.registry.iter().position(|(_, entry)| {
            entry.iter().any(|(key, value)| {
                key == "path" && matches!(value, Scalar::Text(v) if *v == self.path)
            })
        })
    }

    fn planned(self) -> Planned {
        let bytes = dump(&self.registry);
        let changes = self.current.as_deref() != Some(bytes.as_str());
        Planned {
            data: self.data,
            bytes,
            changes,
        }
    }
}

/// `register_project(data, project, today)`: the bytes Python writes to `projects.json`, built without writing
/// (entries and keys in the order the file holds them). `None` when Python writes nothing (no data folder, or a
/// registry it cannot read, which `register_project` swallows).
///
/// # Errors
/// [`Unsupported`] when the registry holds something this port cannot write back byte for byte.
pub fn plan(env: &Env, project: &Path, today: &str) -> Result<Option<Planned>, Unsupported> {
    let Some(mut loaded) = load(env, project)? else {
        return Ok(None);
    };
    let at = loaded.held().unwrap_or_else(|| {
        let name = free_name(&loaded.registry, &loaded.path);
        let entry = vec![("path".to_owned(), Scalar::Text(loaded.path.clone()))];
        loaded.registry.push((name, entry));
        loaded.registry.len() - 1
    });
    let entry = &mut loaded.registry[at].1;
    match entry.iter_mut().find(|(key, _)| key == "seen") {
        Some((_, value)) => *value = Scalar::Text(today.to_owned()),
        None => entry.push(("seen".to_owned(), Scalar::Text(today.to_owned()))),
    }
    Ok(Some(loaded.planned()))
}

/// `set_registry_link(env, project, slug)` for a slug: the project is registered when the registry lacks it
/// (`register_project`, one write), then its `link` key is set (a second write, only when it changes). Best effort,
/// as Python: a registry that cannot be read or written leaves everything as it is.
pub fn set_link(env: &Env, project: &Path, today: &str, slug: &str) {
    let held = matches!(load(env, project), Ok(Some(loaded)) if loaded.held().is_some());
    if !held
        && let Ok(Some(planned)) = plan(env, project, today)
        && write(&planned).is_err()
    {
        return;
    }
    let Ok(Some(mut loaded)) = load(env, project) else {
        return;
    };
    let Some(at) = loaded.held() else {
        return;
    };
    let entry = &mut loaded.registry[at].1;
    match entry.iter_mut().find(|(key, _)| key == "link") {
        Some((_, Scalar::Text(held))) if held == slug => return,
        Some((_, value)) => *value = Scalar::Text(slug.to_owned()),
        None => entry.push(("link".to_owned(), Scalar::Text(slug.to_owned()))),
    }
    let _ = write(&loaded.planned());
}

/// `set_registry_link(env, project, None)`: the `link` key leaves the project's entry (the first one holding its
/// path); nothing is written when the registry lacks the project or its link. Best effort, as Python.
pub fn clear_link(env: &Env, project: &Path) {
    let Ok(Some(mut loaded)) = load(env, project) else {
        return;
    };
    let Some(at) = loaded.held() else {
        return;
    };
    let entry = &mut loaded.registry[at].1;
    match entry.iter().position(|(key, _)| key == "link") {
        Some(place) if !matches!(entry[place].1, Scalar::Null) => {
            entry.remove(place);
        }
        _ => return,
    }
    let _ = write(&loaded.planned());
}

/// `flagged_slug(project, env)`: the slug the registry records for the project; `None` when it records none or the
/// registry cannot be read.
#[must_use]
pub fn flagged_slug(env: &Env, project: &Path) -> Option<String> {
    let path = resolve(project);
    let path = path.to_str()?;
    super::registry::read_registry(env)
        .ok()?
        .iter()
        .find(|entry| entry.raw_path == path)?
        .slug()
        .map(str::to_owned)
}

/// Writes what [`plan`] built, as `_write_registry` does: a temporary file beside the registry, then a replace.
///
/// # Errors
/// The I/O error of the folder, the write or the replace (Python swallows it: the command has succeeded).
pub fn write(planned: &Planned) -> std::io::Result<()> {
    std::fs::create_dir_all(&planned.data)?;
    let target = planned.data.join(REGISTRY_FILE);
    let temp = planned
        .data
        .join(format!("{REGISTRY_FILE}.{}.tmp", std::process::id()));
    let done = std::fs::write(&temp, planned.bytes.as_bytes())
        .and_then(|()| crate::platform::files::replace(&temp, &target));
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// `register_project` for a session start: `Ok` when Python's write would leave `projects.json` as it is (or writes
/// nothing at all).
///
/// # Errors
/// [`Unsupported`] when Python would create or change the file.
pub(crate) fn refresh(env: &Env, project: &Path, today: &str) -> Result<(), Unsupported> {
    match plan(env, project, today)? {
        Some(planned) if planned.changes => Err(Unsupported::new(
            "Python would create or change the registry of projects",
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
