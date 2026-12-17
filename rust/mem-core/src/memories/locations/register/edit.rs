//! The registry edits of `mem projects add` and `remove` (`register_project` with a name, `forget_project`).
//!
//! Unlike the session start's refresh, a registry that cannot be read is an answer here: the edit is [`Edit::Unusable`]
//! and the command refuses (exit 2, nothing written), naming the file, as Python's `mem: the registry of projects ...`
//! does.

use super::{Entry, Loaded, Planned, REGISTRY_FILE, free_name};
use crate::config::{Env, data_dir};
use crate::memories::Unsupported;
use crate::py::json::value::{Beyond, PyValue, parse_value};
use std::io::ErrorKind;
use std::path::PathBuf;

/// What a registry edit decided.
pub enum Edit {
    /// The registry is replaced by this; `name` is the one the project holds (`add`).
    Write { name: String, planned: Planned },
    /// `add`: another path holds the name (`the name N is taken by P`).
    Taken { name: String, path: String },
    /// `remove`: the registry holds no such name.
    Unknown,
    /// The registry file cannot be read, is not JSON or is not a mapping of projects that each have a `path`.
    Unusable,
}

/// The registry as the file holds it, strictly: `None` for what a Python read refuses (an unreadable file, bad JSON,
/// another shape); no entry named `""`, whose lookup `register_project` makes by accident.
fn load_strict(env: &Env, path: String) -> Result<Option<Loaded>, Unsupported> {
    let Some(data) = data_dir(env) else {
        return Err(Unsupported::new("no data folder"));
    };
    let current = match std::fs::read(data.join(REGISTRY_FILE)) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Some(text),
            Err(_) => return Ok(None),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(_) => return Ok(None),
    };
    let mut registry = Vec::new();
    if let Some(file) = &current {
        let parsed = parse_value(file).map_err(|Beyond(why)| Unsupported::new(why))?;
        match parsed.and_then(super::usable) {
            Some(held) => registry = held,
            None => return Ok(None),
        }
    }
    if registry.iter().any(|(name, _)| name.is_empty()) {
        return Err(Unsupported::new("a project registered under an empty name"));
    }
    Ok(Some(Loaded {
        data,
        path,
        current,
        registry,
    }))
}

/// `register_project(data, project, today, name)`: `project` is the resolved folder as text.
///
/// # Errors
/// [`Unsupported`] for a registry this port cannot write back byte for byte.
pub fn add(env: &Env, project: &str, today: &str, name: Option<&str>) -> Result<Edit, Unsupported> {
    let Some(mut loaded) = load_strict(env, project.to_owned())? else {
        return Ok(Edit::Unusable);
    };
    let held = loaded.held().map(|at| loaded.registry[at].0.clone());
    let chosen = match name {
        Some(wanted) => {
            let taken = loaded.registry.iter().find(|(n, _)| n == wanted);
            if let (true, Some((_, entry))) = (held.as_deref() != Some(wanted), taken) {
                return Ok(Edit::Taken {
                    name: wanted.to_owned(),
                    path: text_of(entry, "path"),
                });
            }
            wanted.to_owned()
        }
        None => held
            .clone()
            .unwrap_or_else(|| free_name(&loaded.registry, project)),
    };
    // `reg[name] = {**reg.get(held), "path": ..., "seen": ...}` runs after `del reg[held]`: a renamed entry loses
    // the keys it held, and one that keeps its name keeps them in their order
    let mut entry: Entry = match held.as_deref() {
        Some(old) if old == chosen => loaded
            .registry
            .iter()
            .find(|(n, _)| n == old)
            .map(|(_, e)| e.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    set(&mut entry, "path", project);
    set(&mut entry, "seen", today);
    loaded
        .registry
        .retain(|(n, _)| held.as_ref() == Some(&chosen) || Some(n) != held.as_ref());
    match loaded.registry.iter_mut().find(|(n, _)| *n == chosen) {
        Some((_, slot)) => *slot = entry,
        None => loaded.registry.push((chosen.clone(), entry)),
    }
    Ok(Edit::Write {
        name: chosen,
        planned: loaded.planned(),
    })
}

/// `forget_project(data, name)`.
///
/// # Errors
/// [`Unsupported`] for a registry this port cannot write back byte for byte.
pub fn remove(env: &Env, name: &str) -> Result<Edit, Unsupported> {
    let Some(mut loaded) = load_strict(env, String::new())? else {
        return Ok(Edit::Unusable);
    };
    let Some(at) = loaded.registry.iter().position(|(n, _)| n == name) else {
        return Ok(Edit::Unknown);
    };
    loaded.registry.remove(at);
    Ok(Edit::Write {
        name: name.to_owned(),
        planned: loaded.planned(),
    })
}

/// The registry's file in the data folder, for naming a failed write.
#[must_use]
pub fn registry_file(env: &Env) -> Option<PathBuf> {
    data_dir(env).map(|data| data.join(REGISTRY_FILE))
}

fn text_of(entry: &Entry, key: &str) -> String {
    match entry.iter().find(|(k, _)| k == key) {
        Some((_, PyValue::Str(text))) => text.clone(),
        _ => String::new(),
    }
}

fn set(entry: &mut Entry, key: &str, value: &str) {
    match entry.iter_mut().find(|(k, _)| k == key) {
        Some((_, held)) => *held = PyValue::Str(value.to_owned()),
        None => entry.push((key.to_owned(), PyValue::Str(value.to_owned()))),
    }
}
