//! `propose`: the editor session's two texts, filled into the candidate's `proposal`.

use super::ask::EDITOR;
use super::run::{Run, dict, field};
use crate::driver::Step;
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use mem_core::split_auto::{EDITOR_KEYS, claim_of, json_object};

/// The notes the split moves, each with its claim.
fn moved_notes(run: &Run, info: &PyValue) -> Step<PyValue> {
    let type_error = || PyError::new("TypeError", "moves is no list of paths");
    let PyValue::List(moves) = field(info, "moves")? else {
        return Err(type_error().into());
    };
    let mut notes = Vec::new();
    for rel in moves {
        let PyValue::Str(rel) = rel else {
            return Err(type_error().into());
        };
        let claim =
            claim_of(&run.store.join(rel)).map_err(|why| PyError::new("ValueError", why))?;
        notes.push(dict(vec![
            ("note", PyValue::Str(format!("../{rel}"))),
            ("claim", PyValue::Str(claim)),
        ]));
    }
    Ok(PyValue::List(notes))
}

/// The proposal file's content, or `None` with a failure recorded.
pub(super) fn propose(run: &mut Run, info: &PyValue) -> Step<Option<PyValue>> {
    let base = field(info, "proposal")?;
    let data = dict(vec![
        ("part", field(base, "part")?.clone()),
        ("topic", field(base, "topic")?.clone()),
        ("original", field(info, "original")?.clone()),
        ("destination", field(info, "destination")?.clone()),
        ("notes", moved_notes(run, info)?),
    ]);
    let Some(answer) = run.ask(EDITOR, &data)? else {
        return Ok(None);
    };
    let Some(texts) = json_object(&answer, &EDITOR_KEYS) else {
        run.fail(
            "the editor answer is not a JSON object with parent_text, child_heading and child_text",
        )?;
        return Ok(None);
    };
    let PyValue::Dict(mut proposal) = base.clone() else {
        return Err(PyError::new("TypeError", "proposal is no mapping").into());
    };
    for (key, text) in texts {
        match proposal.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = PyValue::Str(text),
            None => proposal.push((key, PyValue::Str(text))),
        }
    }
    Ok(Some(PyValue::Dict(proposal)))
}
