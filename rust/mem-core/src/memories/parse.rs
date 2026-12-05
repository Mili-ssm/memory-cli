//! Reading one memory from its text, in the order and with the error texts of `memories/parse.py`.

use super::sightings::{
    day_key, is_case, is_version, valid_short, valid_topic, valid_triage_reason,
};
use super::{KINDS, MANUAL, Memory, ORIGINS, REACHES, STATUSES, Scope, TRIAGES, WEIGHTS};
use crate::frontmatter;
use crate::py::{first_line, is_zero_int, iso_date, repr, str_of, strip, truthy};
use crate::yaml::{self, Profile, Value};

/// The reason a text is not a memory: Python's exception name and message.
struct Failure {
    name: &'static str,
    message: String,
}

fn value_error(message: impl Into<String>) -> Failure {
    Failure {
        name: "ValueError",
        message: message.into(),
    }
}

/// The frontmatter mapping, with `dict.get`.
struct Meta<'a>(&'a [(Value, Value)]);

impl<'a> Meta<'a> {
    fn get(&self, key: &str) -> Option<&'a Value> {
        self.0.iter().find_map(|(k, v)| match k {
            Value::Str(name) if name == key => Some(v),
            _ => None,
        })
    }

    /// `meta.get(key)` as text, when it is a string.
    fn text(&self, key: &str) -> Option<&'a str> {
        match self.get(key) {
            Some(Value::Str(s)) => Some(s),
            _ => None,
        }
    }
}

fn shown(value: Option<&Value>) -> String {
    value.map_or_else(|| "None".into(), repr)
}

/// `_date`: a date as an ISO string, `None` when absent.
fn date(value: Option<&Value>, name: &str) -> Result<Option<String>, Failure> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::DateTime { .. }) => Err(value_error(format!("{name} must be a date"))),
        Some(Value::Date(d)) => Ok(Some(d.clone())),
        Some(Value::Str(s)) => iso_date(s).map(Some).map_err(value_error),
        Some(_) => Err(value_error(format!("{name} must be an ISO date"))),
    }
}

/// A date whose error reads as absent (`_lenient_date`).
fn lenient_date(meta: &Meta, key: &str) -> Option<String> {
    date(meta.get(key), key).unwrap_or(None)
}

fn choice(meta: &Meta, key: &str, allowed: &[&'static str]) -> Option<&'static str> {
    let value = meta.text(key)?;
    allowed.iter().find(|a| **a == value).copied()
}

fn checked_enum(
    meta: &Meta,
    key: &str,
    default: Option<&'static str>,
    allowed: &[&'static str],
    label: &str,
) -> Result<&'static str, Failure> {
    let value = meta.get(key);
    let found = match (value, default) {
        (None, Some(d)) => Some(d),
        (Some(Value::Str(s)), _) => allowed.iter().find(|a| **a == s).copied(),
        _ => None,
    };
    found.ok_or_else(|| value_error(format!("unknown {label} {}", shown(value))))
}

fn checked_observed(meta: &Meta) -> Result<String, Failure> {
    match meta.get("observed") {
        None => Ok("1".into()),
        Some(Value::Int(digits)) if !digits.starts_with('-') && !is_zero_int(digits) => {
            Ok(digits.clone())
        }
        Some(_) => Err(value_error("observed must be an integer of at least 1")),
    }
}

fn checked_claim(meta: &Meta) -> Result<String, Failure> {
    match meta.get("claim") {
        Some(Value::Str(claim)) if !strip(claim).is_empty() => Ok(strip(claim).to_owned()),
        _ => Err(value_error("claim is missing")),
    }
}

fn checked_context(meta: &Meta) -> Result<Option<String>, Failure> {
    match meta.get("context") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(value_error("context must be a string")),
    }
}

fn checked_sources(meta: &Meta) -> Result<Vec<String>, Failure> {
    let bad = || value_error("sources must be a list of strings");
    match meta.get("sources") {
        Some(value) if truthy(value) => match value {
            Value::List(items) => items
                .iter()
                .map(|item| match item {
                    Value::Str(s) => Ok(s.clone()),
                    _ => Err(bad()),
                })
                .collect(),
            _ => Err(bad()),
        },
        _ => Ok(Vec::new()),
    }
}

fn checked_valid_until_set(meta: &Meta) -> Result<Option<&'static str>, Failure> {
    match meta.get("valid_until_set") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(s)) if s == MANUAL => Ok(Some(MANUAL)),
        other => Err(value_error(format!(
            "unknown valid_until_set {}",
            shown(other)
        ))),
    }
}

/// `promote`: `no` for a bare `no` (read as false) and for anything equal to false in Python (`0`, `0.0`).
fn promote_of(meta: &Meta) -> Option<&'static str> {
    match meta.get("promote") {
        Some(Value::Str(s)) if s == "no" => Some("no"),
        Some(Value::Str(s)) if s == "done" => Some("done"),
        Some(Value::Bool(false)) => Some("no"),
        Some(Value::Int(digits)) if is_zero_int(digits) => Some("no"),
        Some(Value::Float(f)) if *f == 0.0 => Some("no"),
        _ => None,
    }
}

fn load_of(meta: &Meta) -> Option<&'static str> {
    match meta.get("load") {
        Some(Value::Str(s)) if s == "index" => Some("index"),
        Some(Value::Str(s)) if s == "no" => Some("no"),
        Some(Value::Bool(false)) => Some("no"),
        _ => None,
    }
}

fn moved(meta: &Meta, key: &str) -> Option<String> {
    meta.text(key)
        .filter(|s| !strip(s).is_empty())
        .map(str::to_owned)
}

fn list_of_text<'a>(meta: &'a Meta, key: &str) -> Option<&'a [Value]> {
    match meta.get(key) {
        Some(Value::List(items)) => Some(items),
        _ => None,
    }
}

fn optional_fields(memory: &mut Memory, meta: &Meta) {
    memory.last_observed = lenient_date(meta, "last_observed");
    memory.refuted = lenient_date(meta, "refuted");
    memory.reviewed = lenient_date(meta, "reviewed");
    memory.reworded = lenient_date(meta, "reworded");
    memory.reword_failed = lenient_date(meta, "reword_failed");
    memory.owner_confirmed = lenient_date(meta, "owner_confirmed");
    memory.released = lenient_date(meta, "released");
    memory.moved_on = lenient_date(meta, "moved_on");

    memory.superseded_by = meta.get("superseded_by").filter(|v| truthy(v)).map(str_of);
    memory.general = meta
        .text("general")
        .filter(|s| !strip(s).is_empty())
        .map(str::to_owned);
    memory.short = meta
        .text("short")
        .filter(|s| valid_short(s))
        .map(str::to_owned);
    memory.short_by = (meta.text("short_by") == Some("model")).then_some("model");
    memory.triage = choice(meta, "triage", &TRIAGES);
    memory.triage_reason = meta
        .text("triage_reason")
        .filter(|r| memory.triage == Some("pending") && valid_triage_reason(r))
        .map(str::to_owned);
    memory.topic = meta
        .text("topic")
        .filter(|t| valid_topic(t))
        .map(str::to_owned);
    memory.moved_to = moved(meta, "moved_to");
    memory.moved_from = moved(meta, "moved_from");

    memory.distinct_from = list_of_text(meta, "distinct_from")
        .map(|items| items.iter().map(str_of).collect())
        .unwrap_or_default();
    memory.log = list_of_text(meta, "log")
        .map(|items| {
            items
                .iter()
                .filter_map(|e| match e {
                    Value::Str(s) if is_case(s) => Some(s.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut versions: Vec<String> = list_of_text(meta, "versions")
        .map(|items| {
            items
                .iter()
                .filter_map(|e| match e {
                    Value::Str(s) if is_version(s) => Some(s.clone()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    versions.sort_by(|a, b| day_key(a).cmp(day_key(b)));
    memory.versions = versions;

    memory.promote = promote_of(meta);
    memory.load = load_of(meta);
    memory.origin = choice(meta, "origin", &ORIGINS);
    memory.reach = choice(meta, "reach", &REACHES);
    memory.weight = choice(meta, "weight", &WEIGHTS);
}

fn parse(base: Memory, text: &str) -> Result<Memory, Failure> {
    let parts = frontmatter::split(text).ok_or_else(|| value_error("no YAML frontmatter"))?;
    let loaded = yaml::load(&parts.head(), Profile::Safe).map_err(|e| Failure {
        name: "YAMLError",
        message: e.to_string(),
    })?;
    let Value::Map(pairs) = &loaded else {
        return Err(value_error("frontmatter is not a mapping"));
    };
    let meta = Meta(pairs);
    let mut memory = base;
    memory.kind = checked_enum(&meta, "kind", None, &KINDS, "kind")?;
    memory.claim = checked_claim(&meta)?;
    memory.observed = checked_observed(&meta)?;
    memory.status = checked_enum(&meta, "status", Some("active"), &STATUSES, "status")?;
    memory.context = checked_context(&meta)?;
    memory.sources = checked_sources(&meta)?;
    optional_fields(&mut memory, &meta);
    memory.created = date(meta.get("created"), "created")?;
    memory.valid_until = date(meta.get("valid_until"), "valid_until")?;
    memory.valid_until_set = checked_valid_until_set(&meta)?;
    parts.body.clone_into(&mut memory.body);
    Ok(memory)
}

/// A memory from the text of its file (`memories.parse._parse_text`); a text that is not one gives the base record
/// with `error` set to `<ErrorName>: <first line>`.
#[must_use]
pub fn parse_text(scope: Scope, handle: &str, text: &str) -> Memory {
    let base = Memory::base(scope, handle);
    parse(base.clone(), text).unwrap_or_else(|failure| {
        let mut broken = base;
        broken.error = Some(failure_text(failure.name, &failure.message));
        broken
    })
}

/// `<name>: <message>` cut at its first line, the form of `Memory.error`.
pub(super) fn failure_text(name: &str, message: &str) -> String {
    first_line(&format!("{name}: {message}")).to_owned()
}
