//! The day's due-count cache as Python keeps it (`session/notices.py::_store`): today's entries of the file, with this
//! store's counts added, dumped as `json.dumps(known, indent=2, sort_keys=True) + "\n"`.
//!
//! [`plan`] decides and builds the text; [`DueCache::write`] is the effect, left to the caller so that nothing is
//! written before every decision of the command is made.

use super::super::Unsupported;
use super::super::status::read_text;
use crate::platform::safe_io::replace_file;
use crate::py::json::value::{PyValue, parse_value};
use crate::py::json::{Mode, write_string};
use std::path::{Path, PathBuf};

/// What the temporary file of `tempfile.NamedTemporaryFile` leaves the cache with.
const CACHE_MODE: u32 = 0o600;

/// The cache file as Python writes it after a miss.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueCache {
    path: PathBuf,
    text: String,
}

impl DueCache {
    /// The file's text, `json.dumps` of the day's entries and a newline.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// `_store`'s writes: the folder, then a temporary file replaced over the cache. Python's caller suppresses an
    /// `OSError`, so does this one's: the start has succeeded all the same and a failed write leaves no temporary file.
    pub fn write(&self) {
        if let Some(folder) = self.path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = replace_file(&self.path, self.text.as_bytes(), Some(CACHE_MODE));
    }
}

/// `json.dumps` with `ensure_ascii`, two-space indent and sorted keys, for the values a cache holds.
fn dump(value: &PyValue, level: usize, out: &mut String) -> Result<(), Unsupported> {
    let pad = |out: &mut String, level: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        PyValue::Null => out.push_str("null"),
        PyValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        PyValue::Int(n) => out.push_str(&n.to_string()),
        PyValue::Big(digits) => out.push_str(digits),
        PyValue::Float(_) => {
            return Err(Unsupported::new(
                "a float in the due-count cache that Python rewrites",
            ));
        }
        PyValue::Str(text) => write_string(out, text, Mode::Ascii),
        PyValue::LoneStr(_) => {
            return Err(Unsupported::new("a lone surrogate in the due-count cache"));
        }
        PyValue::List(items) if items.is_empty() => out.push_str("[]"),
        PyValue::List(items) => {
            out.push('[');
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                pad(out, level + 1);
                dump(item, level + 1, out)?;
            }
            pad(out, level);
            out.push(']');
        }
        PyValue::Dict(pairs) if pairs.is_empty() => out.push_str("{}"),
        PyValue::Dict(pairs) => {
            let mut sorted: Vec<&(String, PyValue)> = pairs.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            out.push('{');
            for (at, (key, item)) in sorted.into_iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                pad(out, level + 1);
                write_string(out, key, Mode::Ascii);
                out.push_str(": ");
                dump(item, level + 1, out)?;
            }
            pad(out, level);
            out.push('}');
        }
    }
    Ok(())
}

/// The entries of the cache file as `json.loads` reads it; `None` for a file Python reads as no mapping (missing,
/// unreadable, not JSON, not an object), the cases where both of its callers start from `{}`.
///
/// # Errors
/// [`Unsupported`] for a text Python reads and [`PyValue`] cannot hold (a lone surrogate, an integer past 128 bits,
/// nesting past its bound): Python then keeps or rewrites a file this port cannot judge.
pub(super) fn read(cache: &Path) -> Result<Option<Vec<(String, PyValue)>>, Unsupported> {
    let Some(text) = read_text(cache) else {
        return Ok(None);
    };
    match parse_value(&text) {
        Ok(Some(PyValue::Dict(pairs))) => Ok(Some(pairs)),
        Ok(_) => Ok(None),
        Err(beyond) => Err(Unsupported::new(format!(
            "the due-count cache holds {}",
            beyond.0
        ))),
    }
}

/// Today's entries of the cache file, none for whatever Python's `json.loads(...).items()` raises on.
fn kept(cache: &Path, today: &str) -> Result<Vec<(String, PyValue)>, Unsupported> {
    Ok(read(cache)?
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, v)| {
            matches!(v, PyValue::Dict(_)) && v.get("date").and_then(PyValue::as_text) == Some(today)
        })
        .collect())
}

/// `_store`: the cache after `key` is given `counts` for `today`.
///
/// # Errors
/// [`Unsupported`] for a file Python reads and this port does not (a text `PyValue` cannot hold, a float kept in an entry of
/// today).
pub(super) fn plan(
    cache: &Path,
    key: &str,
    today: &str,
    counts: (usize, usize),
) -> Result<DueCache, Unsupported> {
    let mut known = kept(cache, today)?;
    let count = |n: usize| PyValue::Int(i128::try_from(n).unwrap_or(i128::MAX));
    let entry = PyValue::Dict(vec![
        ("date".to_owned(), PyValue::Str(today.to_owned())),
        ("retests".to_owned(), count(counts.0)),
        ("rereads".to_owned(), count(counts.1)),
    ]);
    known.retain(|(name, _)| name != key);
    known.push((key.to_owned(), entry));
    let mut text = String::new();
    dump(&PyValue::Dict(known), 0, &mut text)?;
    text.push('\n');
    Ok(DueCache {
        path: cache.to_owned(),
        text,
    })
}

#[cfg(test)]
mod tests;
