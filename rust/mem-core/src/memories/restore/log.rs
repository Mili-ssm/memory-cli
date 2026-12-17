//! The newest entry of a record's curation log that no restore has used yet (`memories/journal.py::last_log_entry`
//! with `_parsed_log`, `entry_keys`, `undone_refs`, `is_undone`).
//!
//! The text is read by the caller; a line only Python's `json` reads, or an entry whose fields print differently
//! from `str()` of a Python value this port does not model, is an `Err` with the reason: the call goes to Python.

use super::GroupMember;
use crate::py::json;
use crate::py::strip;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};

/// A log entry as `last_log_entry` returns it, the fields the command uses.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    /// The text of the file before the logged action.
    pub(super) before: String,
    /// The hash of its line: what the undo marker names.
    pub(super) key: String,
    /// `str(entry.get("action"))`.
    pub(super) action: String,
    /// `str(entry.get("t"))[:10]`.
    pub(super) day: String,
    /// The unreadable lines of the log.
    pub(super) skipped: usize,
    /// The entry names a group action (its `group` field is truthy in Python).
    pub(super) grouped: bool,
    /// The `group` when it is text: the one kind of group this port compares as Python does.
    pub(super) group: Option<String>,
    /// The `after` digest when it is text; any other value never equals a digest.
    pub(super) after: Option<String>,
}

fn text_of(entry: &Map<String, Value>, field: &str) -> Option<String> {
    match entry.get(field) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// Python's truth value of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `entry_keys`: a short hash of each line, with `#n` added to the n-th repeat of an identical one.
pub(crate) fn entry_keys(lines: &[&str]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    lines
        .iter()
        .map(|line| {
            let hex = format!("{:.16x}", Sha256::digest(line.as_bytes()));
            let count = seen.entry(hex.clone()).or_insert(0);
            let at = *count;
            *count += 1;
            if at == 0 { hex } else { format!("{hex}#{at}") }
        })
        .collect()
}

/// What `str(value)` prints for a field Python reads as text or `None`; `Err` for any other JSON value.
fn shown(value: Option<&Value>) -> Result<&str, &'static str> {
    match value {
        None | Some(Value::Null) => Ok("None"),
        Some(Value::String(text)) => Ok(text),
        Some(_) => Err("a log entry whose action or time is not text"),
    }
}

/// The restore markers' references: entry keys and line numbers.
#[derive(Default)]
pub(crate) struct Undone {
    keys: HashSet<String>,
    numbers: HashSet<u64>,
}

impl Undone {
    /// `undone_refs`, for one entry. A reference that is `true`/`false` equals a line number in Python, and `-0`
    /// reads as `0` there: both go to Python.
    pub(crate) fn add(&mut self, entry: &Map<String, Value>) -> Result<(), &'static str> {
        if entry.get("action") != Some(&Value::String("restore".to_owned())) {
            return Ok(());
        }
        match entry.get("undone") {
            Some(Value::String(key)) => {
                self.keys.insert(key.clone());
            }
            Some(Value::Number(n)) if n.is_u64() => {
                self.numbers.insert(n.as_u64().unwrap_or(0));
            }
            Some(Value::Number(n)) if n.is_f64() && n.as_f64() == Some(0.0) => {
                return Err(
                    "an undo marker that names a zero in a form this port does not tell apart",
                );
            }
            Some(Value::Bool(_)) => return Err("an undo marker that names a truth value"),
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn has(&self, number: usize, key: &str) -> bool {
        self.keys.contains(key) || self.numbers.contains(&(number as u64))
    }
}

/// A restore writes the logged text back: Python holds a lone surrogate there and fails, this port would read
/// U+FFFD, so the caller refuses rather than write a different text.
pub(super) const LONE_SURROGATE: &str = "a log entry holding a lone surrogate escape";

/// `last_log_entry` over the text of the log, for the memory with this handle.
///
/// # Errors
/// The reason the call goes to Python.
pub(super) fn last_entry(text: &str, handle: &str) -> Result<Option<Found>, &'static str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut skipped = 0;
    let mut parsed: Vec<Option<Map<String, Value>>> = Vec::with_capacity(lines.len());
    for line in &lines {
        let mut entry = None;
        if !strip(line).is_empty() {
            match json::parse_wide(line) {
                Err(_) => return Err("a log line only Python's json reads"),
                Ok(None) => skipped += 1,
                Ok(Some(Value::Object(map))) => {
                    if map.get("handle") == Some(&Value::String(handle.to_owned())) {
                        if json::has_lone_surrogate(line) {
                            return Err(LONE_SURROGATE);
                        }
                        entry = Some(map);
                    }
                }
                Ok(Some(_)) => {}
            }
        }
        parsed.push(entry);
    }
    let mut undone = Undone::default();
    for entry in parsed.iter().flatten() {
        undone.add(entry)?;
    }
    let keys = entry_keys(&lines);
    for (number, entry) in parsed.iter().enumerate().rev() {
        let Some(entry) = entry else { continue };
        let Some(Value::String(before)) = entry.get("before") else {
            continue;
        };
        if undone.has(number, &keys[number]) {
            continue;
        }
        let action = shown(entry.get("action"))?.to_owned();
        let day: String = shown(entry.get("t"))?.chars().take(10).collect();
        return Ok(Some(Found {
            before: before.clone(),
            key: keys[number].clone(),
            action,
            day,
            skipped,
            grouped: truthy(entry.get("group")),
            group: text_of(entry, "group").filter(|text| !text.is_empty()),
            after: text_of(entry, "after"),
        }));
    }
    Ok(None)
}

/// `_restore_group_members` over the text of the store's log: the entries of `group` no restore has undone, oldest
/// first. Every line is read, whatever its handle.
///
/// # Errors
/// The reason the call goes to Python (a line only Python reads, a member Python would fail on).
pub(super) fn group_members(text: &str, group: &str) -> Result<Vec<GroupMember>, &'static str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut parsed: Vec<Option<Map<String, Value>>> = Vec::with_capacity(lines.len());
    for line in &lines {
        parsed.push(match json::parse_wide(line) {
            Err(_) => return Err("a log line only Python's json reads"),
            Ok(Some(Value::Object(map))) => {
                if json::has_lone_surrogate(line) {
                    return Err(LONE_SURROGATE);
                }
                Some(map)
            }
            Ok(_) => None,
        });
    }
    let mut undone = Undone::default();
    for entry in parsed.iter().flatten() {
        undone.add(entry)?;
    }
    let keys = entry_keys(&lines);
    let mut members = Vec::new();
    for (number, entry) in parsed.iter().enumerate() {
        let Some(entry) = entry else { continue };
        let Some(Value::String(before)) = entry.get("before") else {
            continue;
        };
        let same_group = entry.get("group") == Some(&Value::String(group.to_owned()));
        let restore = entry.get("action") == Some(&Value::String("restore".to_owned()));
        if restore || !same_group || undone.has(number, &keys[number]) {
            continue;
        }
        let Some(handle) = text_of(entry, "handle") else {
            return Err("a group entry with no file name");
        };
        let from = match entry.get("from") {
            None => None,
            Some(Value::String(from)) => Some(from.clone()),
            Some(_) => return Err("a group entry whose origin is not text"),
        };
        members.push(GroupMember {
            handle,
            before: before.clone(),
            after: text_of(entry, "after"),
            from,
            key: keys[number].clone(),
        });
    }
    Ok(members)
}

#[cfg(test)]
mod tests {
    use super::{group_members, last_entry};

    fn line(action: &str, before: &str) -> String {
        format!(
            "{{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"{action}\", \"handle\": \"a\", \"before\": \"{before}\"}}"
        )
    }

    #[test]
    fn an_entry_of_the_handle_holding_a_lone_surrogate_goes_to_python() {
        let text = format!(
            "{}\n{{\"handle\": \"a\", \"action\": \"x\", \"before\": \"\\ud800\", \"group\": \"g\"}}\n",
            line("confirm", "one")
        );
        assert!(last_entry(&text, "a").is_err());
        assert!(group_members(&text, "g").is_err());
        let other = "{\"handle\": \"b\", \"before\": \"\\ud800\"}\n";
        assert!(last_entry(&format!("{}\n{other}", line("confirm", "one")), "a").is_ok());
    }

    #[test]
    fn the_newest_entry_of_the_handle_wins_and_unreadable_lines_are_counted() {
        let text = format!(
            "{}\nnot json\n{}\n{{\"handle\": \"b\", \"before\": \"x\"}}\n",
            line("confirm", "one"),
            line("refute", "two")
        );
        let found = last_entry(&text, "a").unwrap().unwrap();
        assert_eq!(
            (
                found.before.as_str(),
                found.action.as_str(),
                found.day.as_str(),
                found.skipped
            ),
            ("two", "refute", "2026-12-06", 1)
        );
    }

    #[test]
    fn an_entry_a_marker_named_by_key_or_by_line_number_is_skipped() {
        let first = line("confirm", "one");
        let second = line("refute", "two");
        let by_key = last_entry(&format!("{first}\n{second}\n"), "a")
            .unwrap()
            .unwrap();
        let marker = format!(
            "{{\"action\": \"restore\", \"handle\": \"a\", \"undone\": \"{}\"}}",
            by_key.key
        );
        let after_key = last_entry(&format!("{first}\n{second}\n{marker}\n"), "a")
            .unwrap()
            .unwrap();
        assert_eq!(after_key.before, "one");
        let by_line = "{\"action\": \"restore\", \"handle\": \"a\", \"undone\": 1}";
        let after_line = last_entry(&format!("{first}\n{second}\n{by_line}\n"), "a")
            .unwrap()
            .unwrap();
        assert_eq!(after_line.before, "one");
    }

    #[test]
    fn a_repeated_line_gets_its_own_key() {
        let same = line("confirm", "one");
        let found = last_entry(&format!("{same}\n{same}\n"), "a")
            .unwrap()
            .unwrap();
        assert!(found.key.ends_with("#1"));
    }

    #[test]
    fn an_entry_with_a_truthy_group_is_marked_as_grouped() {
        let grouped = |extra: &str| {
            let text = format!("{{\"handle\": \"a\", \"before\": \"b\"{extra}}}\n");
            last_entry(&text, "a").unwrap().unwrap().grouped
        };
        assert!(!grouped(""));
        for empty in ["null", "\"\"", "0", "false", "[]", "{}"] {
            assert!(!grouped(&format!(", \"group\": {empty}")), "{empty}");
        }
        for full in ["\"g\"", "1", "true", "[1]", "{\"a\": 1}"] {
            assert!(grouped(&format!(", \"group\": {full}")), "{full}");
        }
    }

    #[test]
    fn what_python_reads_differently_goes_to_python() {
        let marker = |undone: &str| {
            format!(
                "{}\n{{\"action\": \"restore\", \"handle\": \"a\", \"undone\": {undone}}}\n",
                line("confirm", "one")
            )
        };
        assert!(last_entry(&marker("true"), "a").is_err());
        assert!(last_entry(&marker("-0"), "a").is_err());
        assert!(last_entry(&marker("1.5"), "a").is_ok());
        assert!(last_entry("{\"handle\": \"a\", \"before\": 1e999}\n", "a").is_err());
        assert!(last_entry("{\"handle\": \"a\", \"before\": NaN}\n", "a").is_ok());
        let odd = "{\"t\": 5, \"action\": \"x\", \"handle\": \"a\", \"before\": \"b\"}\n";
        assert!(last_entry(odd, "a").is_err());
        assert_eq!(last_entry("\n \n", "a"), Ok(None));
    }

    fn member(handle: &str, group: &str, extra: &str) -> String {
        format!(
            "{{\"action\": \"rename\", \"handle\": \"{handle}\", \"group\": \"{group}\", \"before\": \"b\", \"after\": \"d\"{extra}}}\n"
        )
    }

    #[test]
    fn the_members_are_the_group_entries_no_restore_used_in_log_order() {
        let first = member("a.md", "g", "");
        let second = member("b.md", "g", ", \"from\": \"c.md\"");
        let text = format!(
            "{}{first}{}{second}{}",
            member("x.md", "other", ""),
            "{\"action\": \"restore\", \"handle\": \"z\", \"group\": \"g\", \"before\": \"b\"}\n",
            "not json\n"
        );
        let found = group_members(&text, "g").unwrap();
        let named: Vec<_> = found
            .iter()
            .map(|m| (m.handle.as_str(), m.from.as_deref()))
            .collect();
        assert_eq!(named, [("a.md", None), ("b.md", Some("c.md"))]);
        // a marker for the first one's key leaves the second only
        let marked = format!(
            "{text}{{\"action\": \"restore\", \"handle\": \"a.md\", \"undone\": \"{}\"}}\n",
            found[0].key
        );
        let left = group_members(&marked, "g").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].handle, "b.md");
    }

    #[test]
    fn a_member_python_would_fail_on_goes_to_python() {
        assert!(group_members(&member("a.md", "g", ", \"from\": 3"), "g").is_err());
        let nameless = "{\"group\": \"g\", \"before\": \"b\"}\n";
        assert!(group_members(nameless, "g").is_err());
        assert_eq!(group_members(nameless, "h").unwrap().len(), 0);
        assert!(group_members("{\"before\": 1e999}\n", "g").is_err());
        assert!(group_members("{\"before\": NaN}\n", "g").is_ok());
    }
}
