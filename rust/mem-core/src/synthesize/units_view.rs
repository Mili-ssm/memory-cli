//! The units of a part as the checker's input shows them (`syntheses/units.py` `units` and `fingerprint`), over the
//! parser `notes/synthesis` has, plus the file the checker reads (`pipeline.units_text`).

use super::sections::Part;
use crate::notes::synthesis::{
    Found, RefSpan, is_ref, parse_body, short_digest, unquoted_file, without_references,
};
use crate::py;

/// One unit of a part: a sentence or a table row (`units.Unit`, without its text and span).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// 1-based.
    pub n: usize,
    /// The text without references: trailing ones dropped, inline ones reduced to their label.
    pub plain: String,
    /// The targets (file part) of its references, in order.
    pub refs: Vec<String>,
}

/// The target of a reference link `[label](target)`.
fn target_of<'a>(text: &'a str, r: &RefSpan) -> &'a str {
    &text[r.label_end + 2..r.end - 1]
}

fn owned_by(found: &Found, (a, b): (usize, usize)) -> Vec<&RefSpan> {
    found
        .refs
        .iter()
        .filter(|r| r.start >= a && r.start < b)
        .collect()
}

/// `units.units(text)[0]`: the units of a part's body, numbered from 1.
#[must_use]
pub fn units(text: &str) -> Vec<Unit> {
    let found = parse_body(text);
    found
        .units
        .iter()
        .enumerate()
        .map(|(at, &span)| {
            let refs = owned_by(&found, span);
            Unit {
                n: at + 1,
                refs: refs
                    .iter()
                    .map(|r| unquoted_file(target_of(text, r)))
                    .collect(),
                plain: without_references(text, span, refs),
            }
        })
        .collect()
}

/// `units.fingerprint(text)`: the first ten hex digits of the SHA-256 of the text without its `Sources:` line, its
/// references and surrounding white space.
#[must_use]
pub fn fingerprint(text: &str) -> String {
    let found = parse_body(text);
    let body = without_references(text, (0, found.body_end), found.refs.iter().collect());
    short_digest(py::strip(&body).as_bytes())
}

/// The note targets of a part's `Sources:` line (`units._is_ref`).
pub(super) fn note_sources(part: &Part) -> impl Iterator<Item = &String> {
    part.sources.iter().filter(|target| is_ref(target))
}

/// What the checker's `{UNITS_FILE}` holds (`pipeline.units_text`): per part (not the summary) `## <handle>`, one
/// line per unit `<number> | <text without references> | <targets, or ->`, then `Sources: <note targets>`.
#[must_use]
pub fn units_text(parts: &[Part]) -> String {
    let mut lines = Vec::new();
    for part in parts {
        lines.push(format!("## {}", part.handle));
        for unit in units(&part.text) {
            let refs = if unit.refs.is_empty() {
                "-".to_owned()
            } else {
                unit.refs.join(", ")
            };
            lines.push(format!("{} | {} | {refs}", unit.n, py::squash(&unit.plain)));
        }
        let sources: Vec<&str> = note_sources(part).map(String::as_str).collect();
        lines.push(format!("Sources: {}", sources.join(", ")));
    }
    lines.join("\n") + "\n"
}
