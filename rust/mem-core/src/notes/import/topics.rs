//! The union of the source's `topics.yaml` into the store's (`sources._union_topics`): the ids it adds, the ids it
//! keeps as they were, and the text it appends.
//!
//! The text is Python's `yaml.safe_dump` flow dump, which this port writes only for topics made of plain words
//! (letters, digits, spaces, `-`, `_`, `.`); anything else is handed over.

use crate::files;
use crate::memories::{Outcome, defer_unported};
use crate::yaml::{self, Layout, Profile, Value};
use std::path::Path;

/// What the union gives.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Union {
    pub added: Vec<String>,
    pub kept: Vec<String>,
    /// Appended to the store's `topics.yaml`, one `id: {entry}` line per added id.
    pub text: String,
}

/// The mapping of a `topics.yaml` this port reads; `None` text is a file that is not there.
fn mapping(path: &Path) -> Result<Vec<(String, Value)>, Outcome> {
    let Ok(bytes) = std::fs::read(path) else {
        return defer_unported("a topics.yaml that cannot be read");
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer_unported("a topics.yaml that is not UTF-8");
    };
    if text.contains('\r') {
        return defer_unported("a topics.yaml with carriage returns");
    }
    match yaml::load(&text, Profile::Hub) {
        Ok(Value::Map(pairs)) => pairs
            .into_iter()
            .map(|(key, value)| match key {
                Value::Str(id) => Ok((id, value)),
                _ => defer_unported("a topic id that is not text"),
            })
            .collect(),
        _ => defer_unported("a topics.yaml Python words itself"),
    }
}

fn is_plain(text: &str) -> bool {
    let mut chars = text.chars();
    let letter_first = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let reserved = ["y", "n", "yes", "no", "on", "off", "true", "false", "null"];
    letter_first
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        && !text.ends_with(' ')
        && !text.contains("  ")
        && !reserved.contains(&text.to_ascii_lowercase().as_str())
}

/// The entry with every mapping's keys sorted (`safe_dump` sorts them); `None` for a value outside what this port
/// writes or compares: text, null, and lists and mappings of them.
fn sorted(value: &Value) -> Option<Value> {
    match value {
        Value::Null => Some(Value::Null),
        Value::Str(text) => Some(Value::Str(text.clone())),
        Value::List(items) => items
            .iter()
            .map(sorted)
            .collect::<Option<_>>()
            .map(Value::List),
        Value::Map(pairs) => {
            let mut keyed: Vec<(String, Value)> = Vec::new();
            for (key, item) in pairs {
                let Value::Str(key) = key else { return None };
                keyed.push((key.clone(), sorted(item)?));
            }
            keyed.sort_by(|a, b| a.0.cmp(&b.0));
            Some(Value::Map(
                keyed.into_iter().map(|(k, v)| (Value::Str(k), v)).collect(),
            ))
        }
        _ => None,
    }
}

fn all_plain(value: &Value) -> bool {
    match value {
        Value::Str(text) => is_plain(text),
        Value::Map(pairs) => pairs.iter().all(|(k, v)| all_plain(k) && all_plain(v)),
        _ => false,
    }
}

/// The text of one added topic: `safe_dump({id: entry}, default_flow_style=True, width=10**6).strip()[1:-1]`.
fn line(id: &str, entry: Value) -> Result<String, Outcome> {
    let plain = all_plain(&Value::Str(id.to_owned()))
        && matches!(entry, Value::Map(_))
        && all_plain(&entry);
    if !plain {
        return defer_unported("a topic Python writes in a style this port does not reproduce");
    }
    let wrapped = Value::Map(vec![(Value::Str(id.to_owned()), entry)]);
    let Ok(dumped) = yaml::dump(&wrapped, Layout::Flow) else {
        return defer_unported("a topic this port cannot dump");
    };
    let trimmed = dumped.trim();
    match trimmed.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
        Some(inner) if !inner.contains('\n') => Ok(format!("{inner}\n")),
        _ => defer_unported("a topic Python writes in a style this port does not reproduce"),
    }
}

/// The union of `<src>/topics.yaml` into `<dest>/topics.yaml`; empty when the source has none (or a link).
///
/// # Errors
/// A hand-over: a file this port does not read as Python does.
pub(super) fn union(src: &Path, dest: &Path) -> Result<Union, Outcome> {
    let theirs_path = src.join("topics.yaml");
    if files::is_link(&theirs_path) || !theirs_path.is_file() {
        return Ok(Union::default());
    }
    let theirs = mapping(&theirs_path)?;
    let mine_path = dest.join("topics.yaml");
    if files::is_link(&mine_path) || !mine_path.is_file() {
        return defer_unported("a store without a topics.yaml");
    }
    let mine = mapping(&mine_path)?;
    let mut out = Union::default();
    for (id, entry) in theirs {
        let Some(entry) = sorted(&entry) else {
            return defer_unported("a topic entry this port does not compare");
        };
        match mine.iter().find(|(known, _)| *known == id) {
            None => {
                out.text.push_str(&line(&id, entry)?);
                out.added.push(id);
            }
            Some((_, own)) => {
                let Some(own) = sorted(own) else {
                    return defer_unported("a topic entry this port does not compare");
                };
                if own != entry {
                    out.kept.push(id);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{is_plain, union};

    #[test]
    fn only_plain_words_are_written_by_this_port() {
        assert!(is_plain("Large language models"));
        assert!(is_plain("deep-learning"));
        assert!(!is_plain("yes"));
        assert!(!is_plain("a: b"));
        assert!(!is_plain("2026"));
        assert!(!is_plain("a "));
    }

    #[test]
    fn the_new_topics_are_dumped_with_their_keys_sorted() {
        let dir = tempfile::tempdir().expect("dir");
        let (src, dest) = (dir.path().join("s"), dir.path().join("d"));
        std::fs::create_dir_all(&src).expect("src");
        std::fs::create_dir_all(&dest).expect("dest");
        std::fs::write(
            src.join("topics.yaml"),
            "ml: {parent: computing, description: Machine learning}\nbio: {}\nsame: {a: b}\n",
        )
        .expect("theirs");
        std::fs::write(dest.join("topics.yaml"), "same: {a: c}\n").expect("mine");
        let united = union(&src, &dest).expect("union");
        assert_eq!(united.added, ["ml", "bio"]);
        assert_eq!(united.kept, ["same"]);
        assert_eq!(
            united.text,
            "ml: {description: Machine learning, parent: computing}\nbio: {}\n"
        );
    }
}
