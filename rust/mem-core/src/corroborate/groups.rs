//! The groups a model proposes: which of them hold (`validate_groups`), and the block a verifying session reads.

use super::Lesson;
use crate::memories::Scope;
use crate::py::json::value::PyValue;
use crate::py::squash;
use std::collections::{HashMap, HashSet};

pub const MAX_GROUPS: usize = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub ids: Vec<String>,
    pub claim: String,
    pub context: String,
}

/// The text of a JSON string; a lone surrogate, which a Rust string cannot hold, reads as U+FFFD.
pub(super) fn string(value: &PyValue) -> Option<String> {
    match value {
        PyValue::Str(text) => Some(text.clone()),
        PyValue::LoneStr(points) => Some(
            points
                .iter()
                .map(|&p| char::from_u32(p).unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        ),
        _ => None,
    }
}

/// (ids, claim, context) of an item shaped `{"ids": [str], "claim": str, "context": str (optional)}`.
fn shape(item: &PyValue) -> Option<(Vec<String>, String, String)> {
    let PyValue::List(ids) = item.get("ids")? else {
        return None;
    };
    // an id with a surrogate names the file whose name holds that byte, or nothing
    let ids: Vec<String> = ids
        .iter()
        .map(|id| id.handle_text().or_else(|| string(id)))
        .collect::<Option<_>>()?;
    let claim = string(item.get("claim")?)?;
    let context = match item.get("context") {
        None | Some(PyValue::Null) => String::new(),
        Some(value) => string(value)?,
    };
    (!ids.is_empty()).then_some((ids, claim, context))
}

fn id_problem(
    ids: &[String],
    by_id: &HashMap<&str, &Lesson>,
    used: &HashSet<String>,
) -> Option<String> {
    if let Some(unknown) = ids.iter().find(|id| !by_id.contains_key(id.as_str())) {
        return Some(format!("unknown id {unknown}"));
    }
    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Some("names an id more than once".to_owned());
    }
    ids.iter()
        .any(|id| used.contains(id))
        .then(|| "shares an id with an earlier group".to_owned())
}

fn content_problem(
    ids: &[String],
    claim: &str,
    by_id: &HashMap<&str, &Lesson>,
    kept: usize,
) -> Option<String> {
    if squash(claim).is_empty() {
        return Some("empty claim".to_owned());
    }
    if let [only] = ids {
        let lesson = by_id[only.as_str()];
        if lesson.scope == Scope::Global || lesson.reach() != "general" {
            return Some("one member that is global or of reach project".to_owned());
        }
    }
    (kept >= MAX_GROUPS).then(|| format!("more than {MAX_GROUPS} groups"))
}

/// The group an item makes, or the reason it is dropped.
fn judge(
    item: &PyValue,
    by_id: &HashMap<&str, &Lesson>,
    used: &HashSet<String>,
    kept: usize,
) -> Result<Group, String> {
    let Some((ids, claim, context)) = shape(item) else {
        return Err("not an object with ids, claim and context".to_owned());
    };
    if let Some(why) =
        id_problem(&ids, by_id, used).or_else(|| content_problem(&ids, &claim, by_id, kept))
    {
        return Err(why);
    }
    Ok(Group {
        ids,
        claim: squash(&claim),
        context: squash(&context),
    })
}

/// The groups of the model's whole answer `{"groups": [...]}` that hold, and a reason for each one dropped; any
/// other answer keeps nothing and gives one reason. At most [`MAX_GROUPS`] are kept.
#[must_use]
pub fn validate_groups(raw: &PyValue, lessons: &[Lesson]) -> (Vec<Group>, Vec<String>) {
    let Some(PyValue::List(items)) = raw.get("groups") else {
        let why = "the answer is not an object with a list `groups`";
        return (Vec::new(), vec![why.to_owned()]);
    };
    let by_id: HashMap<&str, &Lesson> = lessons.iter().map(|x| (x.id.as_str(), x)).collect();
    let mut kept = Vec::new();
    let mut reasons = Vec::new();
    let mut used = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        match judge(item, &by_id, &used, kept.len()) {
            Ok(group) => {
                used.extend(group.ids.iter().cloned());
                kept.push(group);
            }
            Err(why) => reasons.push(format!("group {}: {why}", i + 1)),
        }
    }
    (kept, reasons)
}

/// For each group a block for the verifying session: `group <n>`, one `<id>\t<claim>\t<context>` line per member,
/// then `proposed\t<claim>\t<context>`.
///
/// # Panics
/// For a group that names an id `lessons` lacks: groups come from [`validate_groups`] over the same lessons.
#[must_use]
pub fn verification_lines(groups: &[Group], lessons: &[Lesson]) -> Vec<String> {
    let by_id: HashMap<&str, &Lesson> = lessons.iter().map(|x| (x.id.as_str(), x)).collect();
    let mut out = Vec::new();
    for (n, group) in groups.iter().enumerate() {
        out.push(format!("group {}", n + 1));
        for id in &group.ids {
            let m = &by_id[id.as_str()].memory;
            out.push(format!(
                "{id}\t{}\t{}",
                squash(&m.claim),
                squash(m.context.as_deref().unwrap_or(""))
            ));
        }
        out.push(format!(
            "proposed\t{}\t{}",
            squash(&group.claim),
            squash(&group.context)
        ));
    }
    out
}
