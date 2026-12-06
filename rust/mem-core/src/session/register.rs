//! The registry entry a session start refreshes (`memories/locations.py::register_project`, called through
//! `commands/memory/shared.py::register_project`).
//!
//! Python rewrites `projects.json` on every start: the project's `seen` date becomes today, the file is replaced
//! whole with `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"`. This port never writes: it builds the bytes
//! Python would write (entries and keys in the order the file holds them) and compares them with the file. Equal
//! bytes mean Python's write changes nothing, so the start goes on; any difference (a new project, an older `seen`
//! date, a file written some other way) is [`Unsupported`] and the command goes to Python, which writes.
//!
//! A registry Python cannot read (`read_registry` raises `ValueError`, which `register_project` swallows) is not
//! written either, so there is nothing to defer.

use super::Unsupported;
use crate::config::{Env, data_dir};
use crate::pyjson;
use crate::usage::resolve;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::fmt::{self, Write as _};
use std::io::ErrorKind;
use std::path::Path;

const REGISTRY_FILE: &str = "projects.json";

/// A value of an entry this port can write back byte for byte.
enum Scalar {
    Text(String),
    Null,
    Bool(bool),
    Int(String),
}

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reads;
        impl Visitor<'_> for Reads {
            type Value = Scalar;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a text, a boolean, an integer or null")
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

fn text(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `json.dumps(reg, indent=2, ensure_ascii=False) + "\n"` for a registry of scalar-valued entries.
fn dump(registry: &[(String, Vec<(String, Scalar)>)]) -> String {
    if registry.is_empty() {
        return "{}\n".to_owned();
    }
    let mut out = String::from("{\n");
    for (at, (name, entry)) in registry.iter().enumerate() {
        out.push_str("  ");
        text(&mut out, name);
        out.push_str(": {\n");
        for (inner, (key, value)) in entry.iter().enumerate() {
            out.push_str("    ");
            text(&mut out, key);
            out.push_str(": ");
            match value {
                Scalar::Text(v) => text(&mut out, v),
                Scalar::Null => out.push_str("null"),
                Scalar::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
                Scalar::Int(v) => out.push_str(v),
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

fn unsupported(reason: &str) -> Unsupported {
    Unsupported(reason.to_owned())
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

/// `register_project` for a session start: `Ok` when Python's write would leave `projects.json` as it is (or writes
/// nothing at all).
///
/// # Errors
/// [`Unsupported`] when Python would create or change the file.
pub(super) fn refresh(env: &Env, project: &Path, today: &str) -> Result<(), Unsupported> {
    let Some(data) = data_dir(env) else {
        return Ok(());
    };
    let path = resolve(project);
    let path = path
        .to_str()
        .ok_or_else(|| unsupported("a project path that is not UTF-8"))?;
    let bytes = match std::fs::read(data.join(REGISTRY_FILE)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(unsupported(
                "the registry of projects is missing: Python writes it",
            ));
        }
        Err(_) => return Ok(()), // `read_registry` raises: nothing is written
    };
    let Ok(file) = String::from_utf8(bytes) else {
        return Ok(());
    };
    match pyjson::parse(&file) {
        Err(pyjson::OnlyPython) => {
            return Err(unsupported("a registry only Python's json reads"));
        }
        Ok(Some(value)) if usable(&value) => {}
        Ok(_) => return Ok(()),
    }
    let Ok(Ordered(parsed)) = serde_json::from_str::<Ordered<Ordered<Scalar>>>(&file) else {
        return Err(unsupported(
            "a registry entry this port does not write back",
        ));
    };
    let mut registry: Vec<(String, Vec<(String, Scalar)>)> = parsed
        .into_iter()
        .map(|(name, Ordered(entry))| (name, entry))
        .collect();
    let held = registry.iter_mut().find(|(_, entry)| {
        entry
            .iter()
            .any(|(key, value)| key == "path" && matches!(value, Scalar::Text(v) if v == path))
    });
    let Some((_, entry)) = held else {
        return Err(unsupported(
            "a project the registry does not hold: Python registers it",
        ));
    };
    match entry.iter_mut().find(|(key, _)| key == "seen") {
        Some((_, value)) => *value = Scalar::Text(today.to_owned()),
        None => entry.push(("seen".to_owned(), Scalar::Text(today.to_owned()))),
    }
    if dump(&registry) == file {
        Ok(())
    } else {
        Err(unsupported("a registry Python would write differently"))
    }
}

#[cfg(test)]
mod tests;
