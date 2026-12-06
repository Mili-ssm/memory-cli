//! `json.loads` of a state file as Python's `json` module reads it, for the files the engine writes and reads
//! defensively (the rules digest, the curation passes and marks, the fill attempts).

use serde_json::Value;

/// A text Python's `json` reads and `serde_json` does not: `NaN`, `Infinity`, a lone surrogate escape, a number out
/// of range, or nesting deeper than 128. The caller defers to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlyPython;

/// The value of `text`; `Ok(None)` when it is not JSON for either reader (Python raises `ValueError` too).
///
/// # Errors
/// [`OnlyPython`] when `serde_json` fails on text Python reads.
pub fn parse(text: &str) -> Result<Option<Value>, OnlyPython> {
    match serde_json::from_str(text) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let lower = text.to_ascii_lowercase();
            let wider = text.contains("NaN")
                || text.contains("Infinity")
                || lower.contains("\\ud")
                || error.to_string().contains("out of range")
                || error.to_string().contains("recursion limit");
            if wider { Err(OnlyPython) } else { Ok(None) }
        }
    }
}

/// `jobs.read_json`-style reading of one file: its text when it is UTF-8, else nothing (Python's `read_text` fails).
#[must_use]
pub fn read_text(path: &std::path::Path) -> Option<String> {
    String::from_utf8(std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::{OnlyPython, parse};

    #[test]
    fn what_only_python_reads_is_told_apart_from_what_nobody_reads() {
        assert!(parse("{\"a\": 1}").is_ok_and(|v| v.is_some()));
        assert_eq!(parse("{"), Ok(None));
        for text in ["NaN", "[Infinity]", "\"\\ud800\"", "1e999"] {
            assert_eq!(parse(text), Err(OnlyPython), "{text}");
        }
    }
}
