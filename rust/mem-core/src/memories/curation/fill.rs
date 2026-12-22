//! The "no short form" decision kind: established lessons the automatic short-form fill will not write
//! (`corroborate/decide.py`: `fill_wont_write`, `attempt_count`, `fill_key`, `claim_digest`; `commands/common.py`:
//! `_fill_attempts`; `memories/locations.py`: `project_key`).

use super::super::Memory;
use super::super::Unsupported;
use super::super::model::valid_short;
use super::super::rules::eligible;
use super::super::search::Marks;
use crate::files::store_hash;
use crate::py::json;
use serde_json::{Map, Value};
use std::path::Path;

/// Failed fills on one claim after which the fill gives up.
pub const FILL_ATTEMPTS: i64 = 2;
const FILE: &str = "fill-attempts.json";
/// Past this an integer read as a float: its digits are lost, and Python still sees an integer.
const EXACT_INTEGER: f64 = 9.0e18;

/// The fill's attempts per lesson (`fill_key` -> entry); anything missing, unreadable or malformed reads as none.
#[derive(Debug, Clone, Default)]
pub struct Attempts {
    lessons: Map<String, Value>,
}

impl Attempts {
    /// The attempts held by the `lessons` object of a fill state.
    #[must_use]
    pub fn from_lessons(lessons: Map<String, Value>) -> Self {
        Self { lessons }
    }

    /// `_fill_attempts`: the `lessons` object of `corroborate/fill-attempts.json` in the data folder.
    ///
    /// # Errors
    /// [`Unsupported`] for text Python's `json` reads and Rust does not.
    pub fn read(data: Option<&Path>) -> Result<Self, Unsupported> {
        let Some(text) = data.and_then(|dir| json::read_text(&dir.join("corroborate").join(FILE)))
        else {
            return Ok(Self::default());
        };
        let Ok(parsed) = json::parse(&text) else {
            return Err(Unsupported::new(
                "a fill attempts file only Python's json reads",
            ));
        };
        let Some(Value::Object(mut root)) = parsed else {
            return Ok(Self::default());
        };
        let Some(Value::Object(lessons)) = root.remove("lessons") else {
            return Ok(Self::default());
        };
        Ok(Self { lessons })
    }

    /// Whether the fill gave up on the lesson `key` for this claim.
    ///
    /// # Errors
    /// [`Unsupported`] when the entry read has a count too large to tell from a float.
    pub(crate) fn gave_up(&self, key: &str, claim: &str) -> Result<bool, Unsupported> {
        Ok(attempt_count(self.lessons.get(key), &claim_digest(claim))? >= FILL_ATTEMPTS)
    }
}

/// `attempt_count`: attempts stored for a lesson on this claim digest; a malformed entry, or a bool count, reads as
/// zero.
///
/// # Errors
/// [`Unsupported`] when the entry read has a count too large to tell from a float.
pub fn attempt_count(entry: Option<&Value>, digest: &str) -> Result<i64, Unsupported> {
    let Some(Value::Object(entry)) = entry else {
        return Ok(0);
    };
    if entry.get("digest").and_then(Value::as_str) != Some(digest) {
        return Ok(0);
    }
    let Some(count) = entry.get("count") else {
        return Ok(0);
    };
    if huge_count(count) {
        return Err(Unsupported::new("a fill attempt count beyond 64 bits"));
    }
    Ok(count
        .as_i64()
        .or_else(|| count.as_u64().map(|_| i64::MAX))
        .unwrap_or(0))
}

fn huge_count(count: &Value) -> bool {
    count.is_f64() && count.as_f64().is_some_and(|n| n.abs() >= EXACT_INTEGER)
}

/// `claim_digest`: the SHA-256 of the claim as stored.
#[must_use]
pub fn claim_digest(claim: &str) -> String {
    crate::platform::file_journal::sha256_hex(claim.as_bytes())
}

/// `fill_key`: the name of a lesson that does not change between runs; `project_key` is `None` for a global one.
#[must_use]
pub fn fill_key(project_key: Option<&str>, handle: &str) -> String {
    project_key.map_or_else(
        || format!("g:{handle}"),
        |project| format!("{project}:{handle}"),
    )
}

/// `project_key`: the first 12 hexadecimal characters of the SHA-1 of the resolved path; `None` for a path Python
/// cannot encode to UTF-8 (the caller defers).
#[must_use]
pub(in crate::memories) fn project_key(resolved: &Path) -> Option<String> {
    let text = resolved.to_str()?;
    Some(store_hash(text))
}

/// What the "no short form" kind needs from the folder: the attempts, and the project key (`None` for the global
/// folder). `tracked` marks the records `from repository` for this kind only (`mark_repository` in
/// `_decision_nofill`), for a caller whose memories are not marked already (`mem curate`; session start marks
/// them as it loads them, and passes `None`).
#[derive(Debug, Clone, Copy)]
pub struct Fill<'a> {
    pub attempts: &'a Attempts,
    pub project_key: Option<&'a str>,
    pub tracked: Option<&'a Marks>,
}

impl Fill<'_> {
    /// `fill_wont_write`; `memory` is marked by `mark_repository` where the repository tracks it.
    ///
    /// # Errors
    /// [`Unsupported`] from the attempts entry of the lesson.
    pub(crate) fn wont_write(&self, memory: &Memory, today: &str) -> Result<bool, Unsupported> {
        if !(eligible(memory, today)
            && memory.triage != Some("pending")
            && memory.load != Some("index"))
        {
            return Ok(false);
        }
        if memory.short.as_deref().is_some_and(valid_short) {
            return Ok(false);
        }
        let key = fill_key(self.project_key, &memory.handle);
        Ok(self.attempts.gave_up(&key, &memory.claim)?
            || (self.project_key.is_some()
                && (memory.from_repository
                    || (memory.weight == Some("strong") && memory.owner_confirmed.is_none()))))
    }
}

#[cfg(test)]
mod tests {
    use super::{Attempts, claim_digest, project_key};
    use std::path::Path;

    fn attempts(json: &str) -> Attempts {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("corroborate");
        std::fs::create_dir(&folder).expect("folder");
        std::fs::write(folder.join("fill-attempts.json"), json).expect("file");
        Attempts::read(Some(dir.path())).expect("read")
    }

    #[test]
    fn the_hashes_are_python_s() {
        assert_eq!(
            claim_digest("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            project_key(Path::new("abc")).as_deref(),
            Some("a9993e364706")
        );
    }

    #[test]
    fn only_an_integer_count_on_the_present_claim_gives_up() {
        let digest = claim_digest("claim");
        let entry = |count: &str, digest: &str| {
            attempts(&format!(
                r#"{{"lessons": {{"g:a": {{"digest": "{digest}", "count": {count}}}}}}}"#
            ))
        };
        let gave_up = |attempts: Attempts, key: &str| attempts.gave_up(key, "claim");
        assert_eq!(gave_up(entry("2", &digest), "g:a"), Ok(true));
        assert_eq!(gave_up(entry("1", &digest), "g:a"), Ok(false));
        assert_eq!(gave_up(entry("2", "stale"), "g:a"), Ok(false));
        for odd in ["true", "false", "2.0", "\"2\"", "null", "-5"] {
            assert_eq!(gave_up(entry(odd, &digest), "g:a"), Ok(false), "{odd}");
        }
        assert_eq!(gave_up(entry("2", &digest), "g:b"), Ok(false));
        // Only the entry looked up on its present claim defers on a count beyond 64 bits.
        assert!(gave_up(entry("1e30", &digest), "g:a").is_err());
        assert_eq!(gave_up(entry("1e30", "stale"), "g:a"), Ok(false));
        assert_eq!(gave_up(entry("1e30", &digest), "g:b"), Ok(false));
    }

    #[test]
    fn a_malformed_file_reads_as_no_attempts() {
        for text in ["", "[]", "{\"lessons\": []}", "{", "{\"lessons\": 3}"] {
            assert!(attempts(text).lessons.is_empty(), "{text}");
        }
    }
}
