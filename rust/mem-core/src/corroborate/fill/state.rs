//! What the automatic fill remembers between runs (`fill-attempts.json`) and the code check of the writer's
//! proposals.

use super::Filled;
use crate::memories::{Attempts, FILL_ATTEMPTS, Unsupported, attempt_count, short_problems};
use crate::platform::file_journal::sha256_hex;
use crate::py::json::Mode;
use crate::py::json::value::{PyValue, parse_value_state};
use serde_json::{Map, Value};

/// Failed sessions on one set of candidates after which the fill waits for them to change.
pub const FILL_FAILURES: i128 = 3;

type Pairs = Vec<(String, PyValue)>;

/// `{**pairs, key: value}`: the key keeps its place, a new one goes last.
fn set(pairs: &mut Pairs, key: &str, value: PyValue) {
    match pairs.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => pairs.push((key.to_owned(), value)),
    }
}

/// The attempts per lesson and the failed sessions in a row.
#[derive(Debug, Clone, PartialEq)]
pub struct FillState {
    lessons: Pairs,
    failures: i128,
    fingerprint: PyValue,
}

impl FillState {
    /// `_fill_state`: `None` (no file, or one that cannot be read) and a broken text are an empty state.
    ///
    /// # Errors
    /// [`Unsupported`] for a text Python reads and this build cannot, which must not be overwritten.
    pub fn read(text: Option<&str>) -> Result<Self, Unsupported> {
        let parsed = match text {
            Some(text) => parse_value_state(text)
                .map_err(|_| Unsupported::new("a fill attempts file only Python's json reads"))?,
            None => None,
        };
        Ok(Self::from_value(&parsed.unwrap_or(PyValue::Null)))
    }

    /// The state the file's value holds; anything missing or wrong reads as empty, entry by entry.
    #[must_use]
    pub fn from_value(root: &PyValue) -> Self {
        let lessons = match root.get("lessons") {
            Some(PyValue::Dict(pairs)) => pairs
                .iter()
                .filter(|(_, v)| matches!(v, PyValue::Dict(_)))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let failures = root.get("failures");
        let failures_count = match failures.and_then(|f| f.get("count")) {
            Some(PyValue::Int(n)) if *n > 0 => *n,
            Some(PyValue::Bool(true)) => 1,
            _ => 0,
        };
        Self {
            lessons,
            failures: failures_count,
            fingerprint: failures
                .and_then(|f| f.get("fingerprint"))
                .cloned()
                .unwrap_or(PyValue::Null),
        }
    }

    fn entry(&self, key: &str) -> Option<Value> {
        let (_, entry) = self.lessons.iter().find(|(name, _)| name == key)?;
        serde_json::from_str(&entry.dumps(Mode::Utf8)).ok()
    }

    /// The attempts as the candidate choice reads them.
    #[must_use]
    pub fn attempts(&self) -> Attempts {
        let lessons: Map<String, Value> = self
            .lessons
            .iter()
            .filter_map(|(key, _)| Some((key.clone(), self.entry(key)?)))
            .collect();
        Attempts::from_lessons(lessons)
    }

    /// Whether the fill waits: too many failed sessions on these candidates. Other candidates start the count again.
    pub fn waits(&mut self, fingerprint: &str) -> bool {
        if self.fingerprint != PyValue::Str(fingerprint.to_owned()) {
            self.failures = 0;
        }
        self.failures >= FILL_FAILURES
    }

    /// A session or an apply on these candidates failed.
    pub fn failed(&mut self, fingerprint: &str) {
        self.failures += 1;
        self.fingerprint = PyValue::Str(fingerprint.to_owned());
    }

    pub fn succeeded(&mut self) {
        self.failures = 0;
        self.fingerprint = PyValue::Null;
    }

    fn store(&mut self, key: &str, digest: &str, count: i64) {
        let entry = PyValue::Dict(vec![
            ("digest".to_owned(), PyValue::Str(digest.to_owned())),
            ("count".to_owned(), PyValue::Int(count.into())),
        ]);
        set(&mut self.lessons, key, entry);
    }

    /// A short form was written: the lesson is not tried again on this claim.
    pub fn spend(&mut self, key: &str, digest: &str) {
        self.store(key, digest, FILL_ATTEMPTS);
    }

    /// A refused lesson is charged an attempt; true when it was the last one.
    ///
    /// # Errors
    /// [`Unsupported`] from the stored count.
    pub fn charge(&mut self, key: &str, digest: &str) -> Result<bool, Unsupported> {
        let count = attempt_count(self.entry(key).as_ref(), digest)?.saturating_add(1);
        self.store(key, digest, count);
        Ok(count >= FILL_ATTEMPTS)
    }

    /// The file's text, as `json.dumps` writes it.
    #[must_use]
    pub fn dumps(&self) -> String {
        let failures = PyValue::Dict(vec![
            ("count".to_owned(), PyValue::Int(self.failures)),
            ("fingerprint".to_owned(), self.fingerprint.clone()),
        ]);
        PyValue::dumps_pairs(
            &[
                ("lessons".to_owned(), PyValue::Dict(self.lessons.clone())),
                ("failures".to_owned(), failures),
            ],
            Mode::Ascii,
        )
    }
}

/// The name of a set of candidates, from each one's `(key, claim digest)`.
#[must_use]
pub fn fill_fingerprint(mut pairs: Vec<(String, String)>) -> String {
    pairs.sort();
    let list = pairs
        .into_iter()
        .map(|(key, digest)| PyValue::List(vec![PyValue::Str(key), PyValue::Str(digest)]))
        .collect();
    sha256_hex(PyValue::List(list).dumps(Mode::Ascii).as_bytes())
}

/// The writer's proposals through the code check, in the order of the `(id, claim)` lessons: `(id, why it is refused)`
/// and the proposals that passed.
#[must_use]
pub fn screen_proposals(
    lessons: &[(&str, &str)],
    kept: &[Filled],
) -> (Vec<(String, String)>, Vec<Filled>) {
    let mut refused = Vec::new();
    let mut passed = Vec::new();
    for &(id, claim) in lessons {
        let found = kept.iter().find(|one| one.id == id);
        let why = found.map_or_else(
            || Some("no proposal".to_owned()),
            |item| {
                item.problem
                    .clone()
                    .or_else(|| short_problems(claim, &item.short).into_iter().next())
            },
        );
        match why {
            Some(why) => refused.push((id.to_owned(), why)),
            None => passed.extend(found.cloned()),
        }
    }
    (refused, passed)
}

#[cfg(test)]
mod tests;
