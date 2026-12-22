//! `check`: the checker session approves the proposal by its digest, or the candidate is declined.

use super::ask::CHECKER;
use super::run::{Run, dict, field};
use crate::driver::Step;
use mem_core::py::json::value::PyValue;
use mem_core::split_auto::{APPROVE, CHECKER_KEYS, digest_of, json_object};

/// Whether the proposal may be applied.
pub(super) fn check(run: &mut Run, info: &PyValue, proposal: &PyValue) -> Step<bool> {
    let copy = |from: &PyValue, key: &str| field(from, key).cloned();
    let mut case = Vec::new();
    for key in [
        "part",
        "topic",
        "parent_text",
        "child_heading",
        "child_text",
        "expected",
    ] {
        case.push((key, copy(proposal, key)?));
    }
    case.push(("destination", copy(info, "destination")?));
    let digest = digest_of(&dict(case));
    let data = dict(vec![
        ("digest", PyValue::Str(digest.clone())),
        ("original", copy(info, "original")?),
        ("parent_text", copy(proposal, "parent_text")?),
        ("child_heading", copy(proposal, "child_heading")?),
        ("child_text", copy(proposal, "child_text")?),
        ("destination", copy(info, "destination")?),
    ]);
    let Some(answer) = run.ask(CHECKER, &data)? else {
        return Ok(false);
    };
    let verdict = json_object(&answer, &CHECKER_KEYS);
    let said = |name: &str| {
        verdict
            .iter()
            .flatten()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    if said("digest") != Some(digest.as_str()) {
        run.fail("the checker answer is malformed or names another proposal: nothing applied")?;
        return Ok(false);
    }
    if said("verdict") != Some(APPROVE) {
        run.decline(info, "the checker abstained")?;
        return Ok(false);
    }
    Ok(true)
}
