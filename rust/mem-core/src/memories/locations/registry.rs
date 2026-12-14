//! The registry of projects in the data folder (`locations.read_registry`): name -> path, `link`.

use crate::config::{Env, data_dir};
use crate::py::json::value::{PyValue, parse_value};
use std::path::PathBuf;

const REGISTRY_FILE: &str = "projects.json";

/// A registered project: its name and the path as the registry holds it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// The path text exactly as written: `_flagged` compares strings, not path components.
    pub(super) raw_path: String,
    /// The `link` key when present and not null.
    pub(super) link: Option<LinkValue>,
}

/// A `link` value that is not null.
#[derive(Debug, Clone)]
pub(super) enum LinkValue {
    Text(String),
    /// A number, a list, a mapping ...: no slug.
    Other,
}

impl Entry {
    /// The slug of a non-empty string `link`: what `_flagged` reads.
    pub(super) fn slug(&self) -> Option<&str> {
        match self.link.as_ref()? {
            LinkValue::Text(slug) => Some(slug.as_str()).filter(|s| !s.is_empty()),
            LinkValue::Other => None,
        }
    }
}

/// The registry file could not be read or is not the expected shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid;

/// `read_registry`: no entries without a data folder or a file.
///
/// # Errors
/// [`Invalid`] when the file cannot be read, is not JSON, or is not a mapping of mappings with a `path` text.
pub(super) fn read_registry(env: &Env) -> Result<Vec<Entry>, Invalid> {
    let Some(data) = data_dir(env) else {
        return Ok(Vec::new());
    };
    let text = match std::fs::read_to_string(data.join(REGISTRY_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Invalid),
    };
    match parse_value(&text) {
        Ok(Some(value)) => entries(value),
        Ok(None) => Err(Invalid),
        // a value past this model (an integer past 128 bits ...): Python reads it, and only `path` and `link` matter
        Err(_) => serde_entries(&text),
    }
}

/// The entries of a registry read as Python's `json` reads it (`NaN`, `Infinity`, a repeated key: the last wins).
fn entries(value: PyValue) -> Result<Vec<Entry>, Invalid> {
    let PyValue::Dict(pairs) = value else {
        return Err(Invalid);
    };
    pairs
        .into_iter()
        .map(|(name, v)| {
            let raw_path = v.get("path")?.as_text()?.to_owned();
            let link = v
                .get("link")
                .filter(|l| !matches!(l, PyValue::Null))
                .map(|l| {
                    l.as_text()
                        .map_or(LinkValue::Other, |t| LinkValue::Text(t.to_owned()))
                });
            Some(Entry {
                name,
                path: PathBuf::from(&raw_path),
                raw_path,
                link,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Invalid)
}

/// The entries of a registry [`PyValue`] cannot hold, read for their `path` and `link` texts only.
fn serde_entries(text: &str) -> Result<Vec<Entry>, Invalid> {
    let serde_json::Value::Object(map) = serde_json::from_str(text).map_err(|_| Invalid)? else {
        return Err(Invalid);
    };
    map.into_iter()
        .map(|(name, v)| {
            let raw_path = v.get("path")?.as_str()?.to_owned();
            let link = v.get("link").filter(|l| !l.is_null()).map(|l| {
                l.as_str()
                    .map_or(LinkValue::Other, |t| LinkValue::Text(t.to_owned()))
            });
            Some(Entry {
                name,
                path: PathBuf::from(&raw_path),
                raw_path,
                link,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Invalid)
}
