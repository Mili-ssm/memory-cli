//! The backfill's done list (`references.py` `load_done`, `save_done`): store, synthesis handle, section handle
//! and fingerprint, as the JSON text of the file.

use crate::py::json::Mode;
use crate::py::json::dump::{Layout, dumps_with};
use crate::py::json::value::{PyValue, parse_value_state};
use std::collections::BTreeMap;

/// The done list: a JSON object of objects of objects of fingerprints.
#[derive(Debug, Clone, PartialEq)]
pub struct Done(Vec<(String, PyValue)>);

/// Why a file is no done list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// Python's `load_done` gives `({}, False)`: not JSON, or not the shape.
    NotADoneList,
    /// Python reads it and this model cannot hold it (a lone surrogate in a key, a number past 640 digits).
    Beyond,
}

/// The shape: dict of dict of dict of `str` (a lone surrogate is one).
fn is_done_shape(stores: &[(String, PyValue)]) -> bool {
    let dict = |value: &PyValue| match value {
        PyValue::Dict(pairs) => Some(pairs.clone()),
        _ => None,
    };
    stores.iter().all(|(_, syns)| {
        dict(syns).is_some_and(|syns| {
            syns.iter().all(|(_, parts)| {
                dict(parts).is_some_and(|parts| {
                    parts
                        .iter()
                        .all(|(_, fp)| matches!(fp, PyValue::Str(_) | PyValue::LoneStr(_)))
                })
            })
        })
    })
}

/// `load_done`'s reading of a file's text (a file that is not there is [`Done::absent`]).
///
/// # Errors
/// [`Unreadable`] when Python gives `({}, False)`, or when this model cannot hold what Python reads.
pub fn parse_done(text: &str) -> Result<Done, Unreadable> {
    match parse_value_state(text) {
        Ok(Some(PyValue::Dict(stores))) if is_done_shape(&stores) => Ok(Done(stores)),
        Ok(_) => Err(Unreadable::NotADoneList),
        Err(_) => Err(Unreadable::Beyond),
    }
}

/// The pairs under `key` (`setdefault(key, {})`); a value that is no dict cannot be there in a parsed list.
fn entry<'a>(pairs: &'a mut Vec<(String, PyValue)>, key: &str) -> &'a mut Vec<(String, PyValue)> {
    let at = pairs
        .iter()
        .position(|(name, _)| name == key)
        .unwrap_or_else(|| {
            pairs.push((key.to_owned(), PyValue::Dict(Vec::new())));
            pairs.len() - 1
        });
    let slot = &mut pairs[at].1;
    if !matches!(slot, PyValue::Dict(_)) {
        *slot = PyValue::Dict(Vec::new());
    }
    match slot {
        PyValue::Dict(inner) => inner,
        _ => unreachable!("a dict was just made"),
    }
}

impl Done {
    /// The list of a file that is really not there. Only this and [`parse_done`] make a `Done`, so a file that could
    /// not be read is never saved over (`save_done` refuses it).
    #[must_use]
    pub const fn absent() -> Self {
        Self(Vec::new())
    }

    /// The file `save_done` writes: the list with the part entries of one synthesis merged in, as
    /// `json.dumps(data, indent=1, sort_keys=True) + "\n"`.
    #[must_use]
    pub fn saved(mut self, store: &str, handle: &str, entries: &[(String, String)]) -> String {
        let parts = entry(entry(&mut self.0, store), handle);
        for (part, fingerprint) in entries {
            match parts.iter_mut().find(|(name, _)| name == part) {
                Some(slot) => slot.1 = PyValue::Str(fingerprint.clone()),
                None => parts.push((part.clone(), PyValue::Str(fingerprint.clone()))),
            }
        }
        let layout = Layout::indented(1).sorted();
        dumps_with(&PyValue::Dict(self.0), Mode::AsciiSurrogateEscape, layout) + "\n"
    }

    /// The fingerprints of one synthesis of one store (`done.get(store).get(handle, {})`).
    #[must_use]
    pub fn of(&self, store: &str, handle: &str) -> BTreeMap<String, String> {
        let find = |pairs: &'_ [(String, PyValue)], key: &str| {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        let Some(PyValue::Dict(syns)) = find(&self.0, store) else {
            return BTreeMap::new();
        };
        let Some(PyValue::Dict(parts)) = find(&syns, handle) else {
            return BTreeMap::new();
        };
        parts
            .iter()
            .filter_map(|(part, fp)| Some((part.clone(), fp.as_text()?.to_owned())))
            .collect()
    }
}
