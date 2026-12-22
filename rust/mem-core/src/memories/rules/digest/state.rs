//! The memory of the digest step (`digest-attempts.json`), normalised as `corroborate/digest.py` `_digest_state`
//! reads it.

use crate::py::json::value::PyValue;

/// Tries of each heading or line that was not written, and the sessions that failed in a row.
#[derive(Debug, Clone, PartialEq)]
pub struct DigestState {
    /// Key (`heading_key`, `line_key`) and how often it was refused, in the order of the file.
    pub(super) tries: Vec<(String, i128)>,
    failures: i128,
    fingerprint: PyValue,
}

fn positive(value: &PyValue) -> Option<i128> {
    value.as_int().filter(|n| *n > 0)
}

fn get<'a>(value: &'a PyValue, key: &str) -> Option<&'a PyValue> {
    match value {
        PyValue::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

impl DigestState {
    /// The state a file's value holds; anything missing or wrong reads as empty, entry by entry.
    #[must_use]
    pub fn from_value(file: &PyValue) -> Self {
        let tries = match get(file, "tries") {
            Some(PyValue::Dict(pairs)) => pairs
                .iter()
                .filter_map(|(key, n)| Some((key.clone(), positive(n)?)))
                .collect(),
            _ => Vec::new(),
        };
        let failures = get(file, "failures");
        let field = |key| failures.and_then(|f| get(f, key));
        Self {
            tries,
            failures: field("count").and_then(positive).unwrap_or(0),
            fingerprint: field("fingerprint").cloned().unwrap_or(PyValue::Null),
        }
    }

    /// The value the state file holds.
    #[must_use]
    pub fn to_value(&self) -> PyValue {
        let tries = self
            .tries
            .iter()
            .map(|(key, n)| (key.clone(), PyValue::Int(*n)));
        PyValue::Dict(vec![
            ("tries".to_owned(), PyValue::Dict(tries.collect())),
            (
                "failures".to_owned(),
                PyValue::Dict(vec![
                    ("count".to_owned(), PyValue::Int(self.failures)),
                    ("fingerprint".to_owned(), self.fingerprint.clone()),
                ]),
            ),
        ])
    }

    /// The count of failed sessions belongs to one set of texts: another `fingerprint` starts it again. Gives the
    /// count.
    pub fn failures_of(&mut self, fingerprint: &str) -> i128 {
        if self.fingerprint != PyValue::Str(fingerprint.to_owned()) {
            self.failures = 0;
        }
        self.failures
    }

    /// One more session run that gave nothing for the texts of `fingerprint`.
    pub fn count_failure(&mut self, fingerprint: &str) {
        self.failures = self.failures.saturating_add(1);
        self.fingerprint = PyValue::Str(fingerprint.to_owned());
    }

    /// The sessions answered: no failure is counted.
    pub fn clear_failures(&mut self) {
        self.failures = 0;
        self.fingerprint = PyValue::Null;
    }

    pub(super) fn tries_of(&self, key: &str) -> i128 {
        self.tries
            .iter()
            .find(|(k, _)| k == key)
            .map_or(0, |(_, n)| *n)
    }

    pub(super) fn count_try(&mut self, key: String) {
        match self.tries.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n = n.saturating_add(1),
            None => self.tries.push((key, 1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DigestState, PyValue};

    #[test]
    fn failures_count_for_one_set_of_texts() {
        let mut state = DigestState::from_value(&PyValue::Null);
        assert_eq!(state.failures_of("a"), 0);
        state.count_failure("a");
        state.count_failure("a");
        assert_eq!(state.failures_of("a"), 2);
        assert_eq!(state.failures_of("b"), 0, "other texts start again");
        state.count_failure("b");
        assert_eq!(state.failures_of("b"), 1);
        state.clear_failures();
        assert_eq!(state, DigestState::from_value(&PyValue::Null));
    }
}
