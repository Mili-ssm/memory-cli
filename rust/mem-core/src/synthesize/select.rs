//! The parts a backfill session gets and what is written for it (`references.py` `select` and `write_input`).

use super::sections::Part;
use super::units_view::{Unit, fingerprint, note_sources, units, units_text};
use crate::py;
use std::collections::BTreeMap;

/// A part the backfill sends (`select`'s dict).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    pub handle: String,
    /// All its units.
    pub units: Vec<Unit>,
    /// The units without reference.
    pub bare: Vec<Unit>,
    /// Its note targets, as on its `Sources:` line.
    pub sources: Vec<String>,
    pub fingerprint: String,
}

/// `select`: the parts with at least one note source, a unit without reference, and no done entry equal to the
/// part's fingerprint (`done`: section handle to fingerprint).
#[must_use]
pub fn select(parts: &[Part], done: &BTreeMap<String, String>) -> Vec<Selected> {
    parts
        .iter()
        .filter_map(|part| {
            let sources: Vec<String> = note_sources(part).cloned().collect();
            let all = units(&part.text);
            let bare: Vec<Unit> = all.iter().filter(|u| u.refs.is_empty()).cloned().collect();
            let fingerprint = fingerprint(&part.text);
            let due = !sources.is_empty()
                && !bare.is_empty()
                && done.get(&part.handle) != Some(&fingerprint);
            due.then(|| Selected {
                handle: part.handle.clone(),
                units: all,
                bare,
                sources,
                fingerprint,
            })
        })
        .collect()
}

/// The units file `write_input` writes: the checker's units text restricted to the `chosen` parts.
#[must_use]
pub fn input_units(parts: &[Part], chosen: &[Selected]) -> String {
    let text = units_text(parts);
    let mut lines = Vec::new();
    let mut inside = false;
    for line in py::splitlines(&text) {
        if let Some(handle) = line.strip_prefix("## ") {
            inside = chosen.iter().any(|p| p.handle == handle);
        }
        if inside {
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

/// The notes file `write_input` writes: `<target> -> <absolute path>` for the sources of the `chosen` parts, once
/// each. `resolved` gives the path a target names (`document._resolved`), which needs the file system.
#[must_use]
pub fn input_notes(chosen: &[Selected], resolved: impl Fn(&str) -> String) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for target in chosen.iter().flat_map(|p| &p.sources) {
        if !seen.contains(&target.as_str()) {
            seen.push(target);
        }
    }
    seen.iter().fold(String::new(), |mut out, target| {
        out.push_str(target);
        out.push_str(" -> ");
        out.push_str(&resolved(target));
        out.push('\n');
        out
    })
}
