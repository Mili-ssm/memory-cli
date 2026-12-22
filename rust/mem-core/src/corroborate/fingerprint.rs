//! What the model is shown of a lesson, and the fingerprints that say whether it was seen before.
//!
//! The hashes are stored in `seen.json`: they must stay byte-equal to Python's, or every old lesson is paid again.

use super::Lesson;
use crate::py::json::value::PyValue;
use crate::py::json::{Mode, surrogate_of};
use crate::py::squash;
use sha1::{Digest, Sha1};
use std::fmt::Write;

/// `json.dumps([id, reach, claim, context, sorted(sources)], ensure_ascii=False)`: what the model is shown plus the
/// sources, so two different lessons never give the same text.
fn encoded(lesson: &Lesson) -> String {
    let m = &lesson.memory;
    let text = |s: &str| PyValue::Str(s.to_owned());
    let mut sources = m.sources.clone();
    sources.sort();
    PyValue::List(vec![
        text(&lesson.id),
        text(lesson.reach()),
        text(&m.claim),
        m.context.as_deref().map_or(PyValue::Null, text),
        PyValue::List(sources.into_iter().map(PyValue::Str).collect()),
    ])
    .dumps(Mode::Utf8)
}

/// The SHA-1 of `text.encode("utf-8", "replace")`: the stand-in of an invalid byte is `?`.
fn sha1_hex(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if surrogate_of(c).is_some() { '?' } else { c })
        .collect();
    Sha1::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[must_use]
pub fn lesson_fingerprint(lesson: &Lesson) -> String {
    sha1_hex(&encoded(lesson))
}

/// Changes when a lesson appears, goes, gains a source or changes what the model is shown; not with their order.
#[must_use]
pub fn fingerprint(lessons: &[Lesson]) -> String {
    let mut each: Vec<String> = lessons.iter().map(encoded).collect();
    each.sort();
    sha1_hex(&PyValue::List(each.into_iter().map(PyValue::Str).collect()).dumps(Mode::Utf8))
}

/// `<id>\t<reach>\t<claim>\t<context>`, one line each.
#[must_use]
pub fn lesson_lines(lessons: &[Lesson]) -> Vec<String> {
    lessons
        .iter()
        .map(|x| {
            format!(
                "{}\t{}\t{}\t{}",
                x.id,
                x.reach(),
                squash(&x.memory.claim),
                squash(x.memory.context.as_deref().unwrap_or(""))
            )
        })
        .collect()
}
