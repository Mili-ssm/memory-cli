//! The fill file: the items a dry run proposes for the owner, and what of an item may be applied to its record.

use super::super::Item;
use super::Filled;
use crate::memories::rules::eligible;
use crate::memories::{Memory, claim_digest, valid_short, valid_topic};
use crate::py::json::value::PyValue;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `global`, or the registry's name of the project (its path when it has none).
#[must_use]
pub fn scope_name<S: std::hash::BuildHasher>(
    project: Option<&Path>,
    names: &HashMap<PathBuf, String, S>,
) -> String {
    project.map_or_else(
        || "global".to_owned(),
        |path| {
            names
                .get(path)
                .cloned()
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        },
    )
}

/// An item of the dry run's file, in the order of its keys.
#[derive(Debug, Clone, Serialize)]
pub struct DryItem {
    pub id: String,
    pub handle: String,
    pub scope: String,
    pub claim: String,
    pub short: String,
    pub topic: String,
    pub load: &'static str,
    pub claim_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The file the owner edits: an item for every candidate, the proposals first in the order of the answer; one with
/// no proposal says so in `problem`.
#[must_use]
pub fn dry_items(
    candidates: &[Item<'_>],
    mut kept: Vec<Filled>,
    scope_of: impl Fn(&str) -> String,
) -> Vec<DryItem> {
    for (id, _) in candidates {
        if !kept.iter().any(|one| one.id == *id) {
            kept.push(Filled {
                id: id.clone(),
                short: String::new(),
                topic: String::new(),
                problem: Some("no proposal".to_owned()),
            });
        }
    }
    kept.into_iter()
        .filter_map(|one| {
            let (_, m) = candidates.iter().find(|(id, _)| *id == one.id)?;
            Some(DryItem {
                scope: scope_of(&one.id),
                handle: m.handle.clone(),
                claim: m.claim.clone(),
                load: if m.load == Some("index") {
                    "index"
                } else {
                    "yes"
                },
                claim_digest: claim_digest(&m.claim),
                id: one.id,
                short: one.short,
                topic: one.topic,
                problem: one.problem,
            })
        })
        .collect()
}

/// `json.dumps(items, ensure_ascii=False, indent=1)` and a newline.
#[must_use]
pub fn dry_text(items: &[DryItem]) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    // strings and a list of them into a Vec: neither can fail
    let _ = items.serialize(&mut serializer);
    out.push(b'\n');
    String::from_utf8_lossy(&out).into_owned()
}

/// An item with a string id, short and topic. `short` and `topic` are `None` for a text with a lone surrogate, which
/// no record takes.
#[derive(Debug, Clone)]
pub struct FillItem {
    pub id: String,
    pub short: Option<String>,
    pub topic: Option<String>,
    /// The item's own `load`, unchecked; always `None` when nobody read the item.
    pub load: Option<PyValue>,
    raw: PyValue,
}

/// A string of the item: its text, or one that only Python holds.
enum Text {
    Held(String),
    Lone,
}

impl Text {
    fn of(value: Option<&PyValue>) -> Option<Self> {
        match value? {
            PyValue::Str(text) => Some(Self::Held(text.clone())),
            PyValue::LoneStr(_) => Some(Self::Lone),
            _ => None,
        }
    }

    fn held(self) -> Option<String> {
        match self {
            Self::Held(text) => Some(text),
            Self::Lone => None,
        }
    }
}

/// `None` when `raw` is not an object with a string id, short and topic.
#[must_use]
pub fn parse_item(raw: &PyValue, user_read: bool) -> Option<FillItem> {
    Some(FillItem {
        id: Text::of(raw.get("id"))?
            .held()
            .unwrap_or_else(|| "\u{fffd}".to_owned()),
        short: Text::of(raw.get("short"))?.held(),
        topic: Text::of(raw.get("topic"))?.held(),
        load: raw.get("load").filter(|_| user_read).cloned(),
        raw: raw.clone(),
    })
}

/// The record an item's id names.
#[derive(Debug, Clone)]
pub struct Known<'a> {
    pub project: Option<&'a Path>,
    pub memory: &'a Memory,
    pub scope: String,
}

/// `--load`, `--index-only` or `--no-load` for the `load` of an item.
#[must_use]
pub fn load_flag(load: Option<&PyValue>) -> Option<&'static str> {
    match load? {
        PyValue::Str(value) => match value.as_str() {
            "yes" => Some("--load"),
            "index" => Some("--index-only"),
            "no" => Some("--no-load"),
            _ => None,
        },
        _ => None,
    }
}

/// Why `item` is not applied, or `None`. `used` says an earlier item took its id.
#[must_use]
pub fn item_refusal(
    item: &FillItem,
    known: Option<&Known<'_>>,
    used: bool,
    today: &str,
) -> Option<String> {
    let Some(known) = known else {
        return Some(format!("unknown id {}", item.id));
    };
    if used {
        return Some(format!("repeats {}", item.id));
    }
    if !item.short.as_deref().is_some_and(valid_short) {
        return Some("short is not one line of at most 120 characters".to_owned());
    }
    if !item.topic.as_deref().is_some_and(valid_topic) {
        return Some("topic is not one or two lowercase words".to_owned());
    }
    // `load` is `None` for an item nobody read
    if item.load.is_some() && load_flag(item.load.as_ref()).is_none() {
        return Some("load must be yes, index or no".to_owned());
    }
    record_refusal(item, known, today)
}

fn record_refusal(item: &FillItem, known: &Known<'_>, today: &str) -> Option<String> {
    let m = known.memory;
    let differs = |key: &str, held: &str| {
        item.raw
            .get(key)
            .is_some_and(|value| *value != PyValue::Str(held.to_owned()))
    };
    if differs("handle", &m.handle) || differs("scope", &known.scope) {
        return Some("handle or scope does not match its id".to_owned());
    }
    // a record turned off may be turned on again by an item that names `load`
    let turned_on = m.load == Some("no") && !matches!(item.load, None | Some(PyValue::Null));
    let mut seen = m.clone();
    if turned_on {
        seen.load = None;
    }
    (m.triage == Some("pending") || !eligible(&seen, today))
        .then(|| "not a lesson that can load".to_owned())
}

/// The claim the item was made from is still the record's.
#[must_use]
pub fn claim_unchanged(item: &FillItem, memory: &Memory) -> bool {
    item.raw.get("claim_digest") == Some(&PyValue::Str(claim_digest(&memory.claim)))
}

/// The record holds a short form that no model wrote.
#[must_use]
pub fn user_wrote_short(memory: &Memory) -> bool {
    memory.short.as_deref().is_some_and(valid_short) && memory.short_by != Some("model")
}
