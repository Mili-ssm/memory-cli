//! The registry of projects in the data folder (`locations.read_registry`): name -> path, `link`.

use crate::config::{Env, data_dir};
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
    pub(super) link: Option<serde_json::Value>,
}

impl Entry {
    /// The slug of a non-empty string `link`: what `_flagged` reads.
    pub(super) fn slug(&self) -> Option<&str> {
        self.link.as_ref()?.as_str().filter(|s| !s.is_empty())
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
    let serde_json::Value::Object(map) = serde_json::from_str(&text).map_err(|_| Invalid)? else {
        return Err(Invalid);
    };
    map.into_iter()
        .map(|(name, v)| {
            let raw_path = v.get("path")?.as_str()?.to_owned();
            let link = v.get("link").filter(|l| !l.is_null()).cloned();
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
