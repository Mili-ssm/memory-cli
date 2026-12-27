//! The day's due-count cache as Python keeps it (`session/notices.py::_store`): today's entries of the file, with this
//! store's counts added, dumped as `json.dumps(known, indent=2, sort_keys=True) + "\n"`.
//!
//! [`plan`] decides and builds the text; [`DueCache::write`] is the effect, left to the caller so that nothing is
//! written before every decision of the command is made.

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

/// `json.dumps` with `ensure_ascii`, two-space indent and sorted keys, for the values a cache holds; `None` for a value
/// this port does not rewrite (a float, a lone surrogate).
fn dump(value: &PyValue, level: usize, out: &mut String) -> Option<()> {
    let pad = |out: &mut String, level: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        PyValue::Null => out.push_str("null"),
        PyValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        PyValue::Int(n) => out.push_str(&n.to_string()),
        PyValue::Big(digits) => out.push_str(digits),
        PyValue::Float(_) | PyValue::LoneStr(_) => return None,
        PyValue::Str(text) => write_string(out, text, Mode::Ascii),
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
    Some(())
}

/// The entries of the cache file; `None` for a file that is no usable mapping (missing, unreadable, not JSON, not an
/// object, or holding what [`PyValue`] cannot). It is a cache: it is then recounted and written again.
pub(super) fn read(cache: &Path) -> Option<Vec<(String, PyValue)>> {
    match parse_value(&read_text(cache)?) {
        Ok(Some(PyValue::Dict(pairs))) => Some(pairs),
        _ => None,
    }
}

/// Today's entries of the cache file that can be written back; the others are dropped, to be recounted.
fn kept(cache: &Path, today: &str) -> Vec<(String, PyValue)> {
    read(cache)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, v)| {
            matches!(v, PyValue::Dict(_))
                && v.get("date").and_then(PyValue::as_text) == Some(today)
                && dump(v, 0, &mut String::new()).is_some()
        })
        .collect()
}

/// `_store`: the cache after `key` is given `counts` for `today`.
pub(super) fn plan(cache: &Path, key: &str, today: &str, counts: (usize, usize)) -> DueCache {
    let mut known = kept(cache, today);
    let count = |n: usize| PyValue::Int(i128::try_from(n).unwrap_or(i128::MAX));
    let entry = PyValue::Dict(vec![
        ("date".to_owned(), PyValue::Str(today.to_owned())),
        ("retests".to_owned(), count(counts.0)),
        ("rereads".to_owned(), count(counts.1)),
    ]);
    known.retain(|(name, _)| name != key);
    known.push((key.to_owned(), entry));
    let mut text = String::new();
    // every kept entry and the new one can be written (`kept`)
    let _ = dump(&PyValue::Dict(known), 0, &mut text);
    text.push('\n');
    DueCache {
        path: cache.to_owned(),
        text,
    }
}

#[cfg(test)]
mod tests;
