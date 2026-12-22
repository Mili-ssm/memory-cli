//! The verdicts of the verifying session: a group is kept only when its one verdict says yes to everything.

use super::Group;
use crate::py::json::value::PyValue;
use crate::py::strip;
use std::collections::HashMap;

const ANSWERS: [&str; 3] = ["same", "faithful", "general"];

/// The verdicts by the number of the group they name; `None` when one cannot be placed (it may be a refusal of any
/// group).
fn by_group(items: &[PyValue], count: usize) -> Option<HashMap<usize, Vec<&PyValue>>> {
    let mut found: HashMap<usize, Vec<&PyValue>> = HashMap::new();
    for item in items {
        let Some(PyValue::Int(n)) = item.get("group") else {
            return None;
        };
        let n = usize::try_from(*n)
            .ok()
            .filter(|n| (1..=count).contains(n))?;
        found.entry(n).or_default().push(item);
    }
    Some(found)
}

/// What one verdict fails of `group`.
fn failures(verdict: &PyValue, group: &Group) -> Vec<String> {
    let mut failed = Vec::new();
    let reason = match verdict.get("reason") {
        Some(PyValue::Str(text)) => !strip(text).is_empty(),
        Some(PyValue::LoneStr(_)) => true,
        _ => false,
    };
    if !reason {
        failed.push("reason is empty or missing".to_owned());
    }
    for key in ANSWERS {
        // a group with a global member keeps that record's wording: the proposed claim is not used
        if key == "faithful" && group.ids.iter().any(|id| id.starts_with("g:")) {
            continue;
        }
        let yes = match verdict.get(key) {
            None => key == "same" && group.ids.len() == 1,
            Some(answer) => *answer == PyValue::Bool(true),
        };
        if !yes {
            failed.push(format!("{key} is not true"));
        }
    }
    failed
}

/// The groups that hold under `{"verdicts": [{"group": n, "reason": str, "same": bool, "faithful": bool,
/// "general": bool}]}`, and a reason line for each one not kept; a malformed answer keeps nothing.
#[must_use]
pub fn validate_verdicts(raw: &PyValue, groups: &[Group]) -> (Vec<Group>, Vec<String>) {
    let nothing = |why: &str| (Vec::new(), vec![why.to_owned()]);
    let Some(PyValue::List(items)) = raw.get("verdicts") else {
        return nothing("the answer is not an object with a list `verdicts`");
    };
    let Some(verdicts) = by_group(items, groups.len()) else {
        return nothing("a verdict does not name an existing group by its number: nothing is kept");
    };
    let mut kept = Vec::new();
    let mut reasons = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let failed = match verdicts.get(&(i + 1)).map(Vec::as_slice) {
            None => vec!["no verdict".to_owned()],
            Some([one]) => failures(one, group),
            Some(_) => vec!["more than one verdict".to_owned()],
        };
        if failed.is_empty() {
            kept.push(group.clone());
        } else {
            reasons.push(format!("group {}: {}", i + 1, failed.join("; ")));
        }
    }
    (kept, reasons)
}
