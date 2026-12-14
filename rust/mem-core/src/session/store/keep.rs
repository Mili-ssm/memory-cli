//! The day's due-count cache as Python keeps it (`session/notices.py::_store`): today's entries of the file, with this
//! store's counts added, dumped as `json.dumps(known, indent=2, sort_keys=True) + "\n"`.
//!
//! [`plan`] decides and builds the text; [`DueCache::write`] is the effect, left to the caller so that nothing is
//! written before every decision of the command is made.

use super::super::Unsupported;
use super::super::status::{parse, read_text};
use crate::platform::safe_io::replace_file;
use crate::py::json::{Mode, write_string};
use serde_json::{Map, Value};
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
fn dump(value: &Value, level: usize, out: &mut String) -> Result<(), Unsupported> {
    let pad = |out: &mut String, level: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) if n.is_i64() || n.is_u64() => out.push_str(&n.to_string()),
        Value::Number(_) => {
            return Err(Unsupported::new(
                "a float in the due-count cache that Python rewrites",
            ));
        }
        Value::String(text) => write_string(out, text, Mode::Ascii),
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Array(items) => {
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
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (at, key) in keys.into_iter().enumerate() {
                if at > 0 {
                    out.push(',');
                }
                pad(out, level + 1);
                write_string(out, key, Mode::Ascii);
                out.push_str(": ");
                dump(&map[key], level + 1, out)?;
            }
            pad(out, level);
            out.push('}');
        }
    }
    Ok(())
}

/// Today's entries of the cache file, `{}` for whatever Python's `json.loads(...).items()` raises on.
fn kept(cache: &Path, today: &str) -> Result<Map<String, Value>, Unsupported> {
    let Some(text) = read_text(cache) else {
        return Ok(Map::new());
    };
    let Some(Value::Object(known)) = parse(&text)? else {
        return Ok(Map::new());
    };
    Ok(known
        .into_iter()
        .filter(|(_, v)| {
            v.as_object()
                .is_some_and(|o| o.get("date").and_then(Value::as_str) == Some(today))
        })
        .collect())
}

/// `_store`: the cache after `key` is given `counts` for `today`.
///
/// # Errors
/// [`Unsupported`] for a file Python reads and this port does not (a number serde refuses, a float kept in an entry of
/// today).
pub(super) fn plan(
    cache: &Path,
    key: &str,
    today: &str,
    counts: (usize, usize),
) -> Result<DueCache, Unsupported> {
    let mut known = kept(cache, today)?;
    let entry = serde_json::json!({"date": today, "retests": counts.0, "rereads": counts.1});
    known.insert(key.to_owned(), entry);
    let mut text = String::new();
    dump(&Value::Object(known), 0, &mut text)?;
    text.push('\n');
    Ok(DueCache {
        path: cache.to_owned(),
        text,
    })
}

#[cfg(test)]
mod tests;
