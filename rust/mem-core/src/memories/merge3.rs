//! The three-way merge of one memory file, the Rust twin of `memories/merge3.py`: text in, text out. The caller is
//! git's merge driver (`mem history merge-file`), which keeps the effects (reading, writing, the git fallback).
//!
//! The result is [`Merge::Conflict`] where Python returns `None`. [`Merge::Unsupported`] is a case this port does not
//! answer as Python does (a key that is not text, a counter beyond 128 bits, a value the emitter refuses): the
//! caller hands the call over before any write.

use super::model::{MANUAL, Memory, Scope};
use super::parse::{date, parse_text};
use super::sightings::{day_key, merged_log, standing};
use crate::frontmatter;
use crate::py::PyError;
use crate::yaml::python::truthy;
use crate::yaml::{self, Layout, Profile, Value, same_key};

/// What the merge of three texts came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Merge {
    Merged(String),
    /// No rule joins the two sides (Python's `None`): git's own merge decides.
    Conflict,
    Unsupported(&'static str),
}

enum Stop {
    Conflict,
    Unsupported(&'static str),
}

impl From<PyError> for Stop {
    fn from(_: PyError) -> Self {
        Stop::Conflict
    }
}

type Found<T> = Result<T, Stop>;
type Meta = Vec<(Value, Value)>;

const COUNTER: &str = "observed";
const SET_KEYS: [&str; 4] = ["sources", "log", "distinct_from", "versions"];
const EARLIER: [&str; 1] = ["created"];
const LATER: [&str; 7] = [
    "last_observed",
    "reviewed",
    "reworded",
    "reword_failed",
    "owner_confirmed",
    "refuted",
    "released",
];
const LEADING: [&str; 2] = ["kind", "claim"];
/// `write._RENDER_ORDER`.
const RENDER_ORDER: [&str; 24] = [
    "created",
    "observed",
    "status",
    "context",
    "valid_until",
    "valid_until_set",
    "sources",
    "origin",
    "reach",
    "weight",
    "owner_confirmed",
    "triage",
    "triage_reason",
    "released",
    "general",
    "short",
    "short_by",
    "topic",
    "load",
    "log",
    "versions",
    "reviewed",
    "reworded",
    "reword_failed",
];
const RENDER_ALWAYS: [&str; 2] = ["observed", "status"];

fn is_key(key: &Value, name: &str) -> bool {
    matches!(key, Value::Str(text) if text == name)
}

fn get<'a>(meta: &'a Meta, name: &str) -> Option<&'a Value> {
    meta.iter()
        .find_map(|(key, value)| is_key(key, name).then_some(value))
}

/// Python's `==` on two loaded values (`1 == 1.0 == True`, mappings without order).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter().all(|(key, value)| {
                    y.iter()
                        .any(|(other, v)| same_key(key, other) && same(value, v))
                })
        }
        (Value::List(_) | Value::Map(_), _) | (_, Value::List(_) | Value::Map(_)) => false,
        _ => same_key(a, b),
    }
}

fn same_opt(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => same(x, y),
        _ => false,
    }
}

/// `_changed_side`: the value of the side that changed from `b`; `None` when both changed to different values.
fn changed_side<T: Copy>(b: T, o: T, t: T, eq: impl Fn(T, T) -> bool) -> Option<T> {
    if eq(o, b) {
        Some(t)
    } else if eq(t, b) || eq(o, t) {
        Some(o)
    } else {
        None
    }
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

/// `_counter`: the count only grows from its base.
fn counter(b: Option<&Value>, o: Option<&Value>, t: Option<&Value>) -> Found<Value> {
    if b.is_some() && (o.is_none() || t.is_none()) {
        return Err(Stop::Conflict);
    }
    let mut numbers = [0_i128; 3];
    for (slot, value) in numbers.iter_mut().zip([b, o, t]) {
        *slot = match value {
            None => 1,
            Some(Value::Int(digits)) => digits
                .parse()
                .map_err(|_| Stop::Unsupported("a counter beyond 128 bits"))?,
            Some(_) => return Err(Stop::Conflict),
        };
    }
    let [base, ours, theirs] = numbers;
    let merged = if b.is_none() {
        ours.max(theirs)
    } else if ours < base || theirs < base {
        return Err(Stop::Conflict);
    } else {
        base + (ours - base) + (theirs - base)
    };
    Ok(Value::Int(merged.to_string()))
}

/// `_as_list`: absent or null reads as empty; anything but a list of text is a conflict.
fn as_list(value: Option<&Value>) -> Found<Vec<String>> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::List(items)) => items
            .iter()
            .map(|item| match item {
                Value::Str(s) => Ok(s.clone()),
                _ => Err(Stop::Conflict),
            })
            .collect(),
        Some(_) => Err(Stop::Conflict),
    }
}

/// `_set_merge`: ours' entries that theirs did not remove, then theirs' entries that are new, each once.
fn set_merge(b: Option<&Value>, o: Option<&Value>, t: Option<&Value>) -> Found<Vec<String>> {
    let (base, ours, theirs) = (as_list(b)?, as_list(o)?, as_list(t)?);
    let kept = ours
        .iter()
        .filter(|e| !base.contains(e) || theirs.contains(e));
    let added = theirs
        .iter()
        .filter(|e| !base.contains(e) && !ours.contains(e));
    let mut merged: Vec<String> = Vec::new();
    for entry in kept.chain(added) {
        if !merged.contains(entry) {
            merged.push(entry.clone());
        }
    }
    Ok(merged)
}

fn list_of(
    key: &str,
    b: Option<&Value>,
    o: Option<&Value>,
    t: Option<&Value>,
) -> Found<Vec<String>> {
    let mut merged = set_merge(b, o, t)?;
    match key {
        "log" => {
            let mut keep = Memory::base(Scope::Global, "");
            keep.log = merged;
            Ok(merged_log(&keep, &Memory::base(Scope::Global, "")))
        }
        "versions" => {
            merged.sort_by(|a, b| day_key(a).cmp(day_key(b)));
            Ok(merged)
        }
        _ => Ok(merged),
    }
}

/// `_later_or_earlier`: the earliest `created`, else the latest date of the two sides; `None` when neither has one.
fn later_or_earlier(key: &str, o: Option<&Value>, t: Option<&Value>) -> Found<Option<Value>> {
    let mut found = Vec::new();
    for side in [o, t] {
        found.extend(date(side, key)?);
    }
    let pick = if EARLIER.contains(&key) {
        found.into_iter().min()
    } else {
        found.into_iter().max()
    };
    Ok(pick.map(Value::Str))
}

/// `_marked`: whether the record carries the manual mark of its end date.
fn marked(meta: &Meta) -> Found<bool> {
    match get(meta, "valid_until_set") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Str(mark)) if mark == MANUAL => Ok(true),
        Some(_) => Err(Stop::Conflict),
    }
}

type End = (Option<String>, bool);

fn end_of(meta: &Meta) -> Found<End> {
    Ok((
        date(get(meta, "valid_until"), "valid_until")?,
        marked(meta)?,
    ))
}

/// `_end_pair`: the merged (`valid_until`, marked), judged as a pair against the base: one side changed it, its pair;
/// both did, a marked side beats an unmarked one; both marked, a cleared date wins, else the later; neither marked,
/// a changed side wins and two different dates give the later (no date wins).
fn end_pair(base: &Meta, ours: &Meta, theirs: &Meta) -> Found<End> {
    let (was, mine, theirs_end) = (end_of(base)?, end_of(ours)?, end_of(theirs)?);
    let later = |first: &Option<String>, second: &Option<String>| match (first, second) {
        (Some(first), Some(second)) => Some(first.max(second).clone()),
        _ => None,
    };
    Ok(if mine == was {
        theirs_end
    } else if theirs_end == was || mine == theirs_end {
        mine
    } else if mine.1 != theirs_end.1 {
        if mine.1 { mine } else { theirs_end }
    } else if mine.1 {
        (later(&mine.0, &theirs_end.0), true)
    } else {
        let found = changed_side(&was.0, &mine.0, &theirs_end.0, |left, right| left == right);
        (
            found.map_or_else(|| later(&mine.0, &theirs_end.0), Clone::clone),
            false,
        )
    })
}

/// `_status`: leaving `active` is taken only when the other side is byte-equal to the base.
fn status(
    b: Option<&Value>,
    o: Option<&Value>,
    t: Option<&Value>,
    edited: (bool, bool),
) -> Found<Value> {
    let active = text("active");
    let [base, ours, theirs] = [b, o, t].map(|v| v.unwrap_or(&active));
    if same(ours, theirs) {
        return Ok(ours.clone());
    }
    let hashable = |v: &Value| !matches!(v, Value::List(_) | Value::Map(_));
    if !hashable(ours) || !hashable(theirs) || !(same(base, ours) || same(base, theirs)) {
        return Err(Stop::Conflict);
    }
    let ours_moved = !same(ours, base);
    if same(base, &active) && (if ours_moved { edited.1 } else { edited.0 }) {
        return Err(Stop::Conflict);
    }
    Ok(if ours_moved { ours } else { theirs }.clone())
}

fn merge_value(
    key: &str,
    sides: [Option<&Value>; 3],
    edited: (bool, bool),
) -> Found<Option<Value>> {
    let [b, o, t] = sides;
    if key == COUNTER {
        counter(b, o, t).map(Some)
    } else if key == "status" {
        status(b, o, t, edited).map(Some)
    } else if SET_KEYS.contains(&key) {
        let entries = list_of(key, b, o, t)?;
        Ok(Some(Value::List(
            entries.into_iter().map(Value::Str).collect(),
        )))
    } else if EARLIER.contains(&key) || LATER.contains(&key) {
        later_or_earlier(key, o, t)
    } else {
        // `_scalar`: the side that changed from the base; two different changes are a conflict
        changed_side(b, o, t, same_opt)
            .map(|found: Option<&Value>| found.cloned())
            .ok_or(Stop::Conflict)
    }
}

/// `_merge_meta`: the merged frontmatter, in the order of ours' keys then theirs' new ones.
fn merge_meta(base: &Meta, ours: &Meta, theirs: &Meta, edited: (bool, bool)) -> Found<Meta> {
    let (end, mark) = end_pair(base, ours, theirs)?;
    let mut merged: Meta = Vec::new();
    let mut seen: Vec<&Value> = Vec::new();
    for (key, _) in ours.iter().chain(theirs) {
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let Value::Str(name) = key else {
            return Err(Stop::Unsupported("a frontmatter key that is not text"));
        };
        let sides = [base, ours, theirs].map(|side| get(side, name));
        let value = match name.as_str() {
            "valid_until_set" => Some(if mark { text(MANUAL) } else { Value::Null }),
            "valid_until" => Some(end.clone().map_or(Value::Null, Value::Str)),
            _ => merge_value(name, sides, edited)?,
        };
        let null_both =
            matches!(sides[1], Some(Value::Null)) && matches!(sides[2], Some(Value::Null));
        match value {
            None => {}
            Some(Value::Null) if !null_both => {}
            Some(value) => merged.push((key.clone(), value)),
        }
    }
    Ok(merged)
}

/// `_merge_body`: the scalar rule, except that two bodies which both grew from a base body (empty, or ending with a
/// newline) keep both additions, ours' first.
fn merge_body(base: Option<&str>, ours: &str, theirs: &str) -> Found<String> {
    let start = base.unwrap_or("");
    if let Some(found) = changed_side(start, ours, theirs, |x, y| x == y) {
        return Ok(found.to_owned());
    }
    match base {
        Some(base)
            if (base.is_empty() || base.ends_with('\n'))
                && ours.starts_with(base)
                && theirs.starts_with(base) =>
        {
            let (mine, others) = (&ours[base.len()..], &theirs[base.len()..]);
            Ok(if others.starts_with(mine) {
                theirs.to_owned()
            } else if mine.starts_with(others) {
                ours.to_owned()
            } else if mine.ends_with('\n') {
                format!("{base}{mine}{others}")
            } else {
                format!("{base}{mine}\n{others}")
            })
        }
        _ => Err(Stop::Conflict),
    }
}

/// `_dump`: the frontmatter in the order `write._render` writes it, unknown keys after the known ones; a known key
/// with an empty value is left out (`observed` and `status` stay) and its dates are ISO strings; an unknown key keeps
/// its value as it is, a date included (`_DATE_KEYS` are all known keys, so Python never stringifies it).
fn dump(meta: &Meta) -> Found<Meta> {
    let known = || LEADING.iter().chain(&RENDER_ORDER);
    let mut out: Meta = Vec::new();
    for key in known() {
        let Some(value) = get(meta, key) else {
            continue;
        };
        if LEADING.contains(key) || truthy(value) || RENDER_ALWAYS.contains(key) {
            out.push((text(key), iso(value)?));
        }
    }
    for (key, value) in meta {
        if !known().any(|name| is_key(key, name)) {
            out.push((key.clone(), value.clone()));
        }
    }
    Ok(out)
}

/// A date of a known key as its ISO string. A time is refused here although the record writer now writes one:
/// Python's merge render writes a time as its `isoformat()` string, which this port has not proven for a time, and no
/// merge path needs it.
fn iso(value: &Value) -> Found<Value> {
    match value {
        Value::Date(day) => Ok(Value::Str(day.clone())),
        Value::DateTime { .. } => Err(Stop::Unsupported("a time in the frontmatter")),
        other => Ok(other.clone()),
    }
}

/// `_render_text`.
fn render(meta: &Meta, body: &str) -> Found<String> {
    let head = yaml::dump(&Value::Map(dump(meta)?), Layout::Block)
        .map_err(|_| Stop::Unsupported("a value the YAML emitter does not write"))?;
    Ok(format!("---\n{head}---\n{body}"))
}

/// `_split`: the frontmatter mapping and the body; anything else is a conflict.
fn split(text: &str) -> Found<(Meta, &str)> {
    let parts = frontmatter::split(text).ok_or(Stop::Conflict)?;
    match yaml::load(&parts.head(), Profile::Safe) {
        Ok(Value::Map(pairs)) => Ok((pairs, parts.body)),
        // PyYAML builds these (a set, bytes) and merges the file; the loader here does not
        Err(error) if error.is_tag_pyyaml_builds() => Err(Stop::Unsupported(
            "a YAML tag PyYAML builds (!!binary, !!set, !!omap, !!pairs)",
        )),
        // any other load error is a `yaml.YAMLError`, which Python turns into `None`
        _ => Err(Stop::Conflict),
    }
}

/// `_check_readable`: every side given must read, and CRLF is not normalized.
fn check_readable(sides: [Option<&str>; 3]) -> Found<()> {
    for side in sides.into_iter().flatten() {
        if side.contains("\r\n") {
            return Err(Stop::Conflict);
        }
        split(side)?;
    }
    Ok(())
}

fn merge_parsed(base: Option<&str>, ours: &str, theirs: &str, scope: Scope) -> Found<String> {
    let (base_meta, base_body) = match base {
        Some(text) => {
            let (meta, body) = split(text)?;
            (meta, Some(body))
        }
        None => (Vec::new(), None),
    };
    let (our_meta, our_body) = split(ours)?;
    let (their_meta, their_body) = split(theirs)?;
    let edited = (base != Some(ours), base != Some(theirs));
    let mut meta = merge_meta(&base_meta, &our_meta, &their_meta, edited)?;
    let body = merge_body(base_body, our_body, their_body)?;
    let rendered = render(&meta, &body)?;
    // the writer would refuse a result the parser rejects
    let record = parse_text(scope, "", &rendered);
    if record.error.is_some() {
        return Err(Stop::Conflict);
    }
    // the derived field: a record the union of sessions establishes loses its end date, unless it is marked manual.
    // `today` is not needed: Python's `standing_changes` clears `valid_until` only when its value is `None`, which
    // `Lifetimes.end` yields only for a missing lifetime (the built-in `unconfirmed` one exists), so any other
    // standing keeps the key whatever the day.
    if standing(&record) == Some("established") && record.valid_until_set != Some(MANUAL) {
        meta.retain(|(key, _)| !is_key(key, "valid_until"));
        return render(&meta, &body);
    }
    Ok(rendered)
}

/// The text of the memory file that joins `ours` and `theirs`, which both grew from `base` (`None`: both sides added
/// the file); `scope` is the record's scope. Byte-equal sides return `ours` as it is; every side must parse; a side
/// byte-equal to the base returns the other as it is; then the rules.
#[must_use]
pub fn merge_texts(base: Option<&str>, ours: &str, theirs: &str, scope: Scope) -> Merge {
    if ours == theirs {
        return Merge::Merged(ours.to_owned());
    }
    let merged = check_readable([base, Some(ours), Some(theirs)]).and_then(|()| match base {
        Some(base) if theirs == base => Ok(ours.to_owned()),
        Some(base) if ours == base => Ok(theirs.to_owned()),
        _ => merge_parsed(base, ours, theirs, scope),
    });
    match merged {
        Ok(text) => Merge::Merged(text),
        Err(Stop::Conflict) => Merge::Conflict,
        Err(Stop::Unsupported(why)) => Merge::Unsupported(why),
    }
}

#[cfg(test)]
mod tests;
