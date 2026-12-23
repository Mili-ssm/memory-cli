//! The union of the source's `topics.yaml` into the store's (`sources._union_topics`): the ids it adds, the ids it
//! keeps as they were, and the text it appends.
//!
//! The text is Python's `yaml.safe_dump` flow dump of `{id: entry}`.

use super::failed;
use crate::files;
use crate::memories::Outcome;
use crate::py;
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

/// The mapping of a `topics.yaml`, read as Python does (no BOM, any line ends); an empty file is no topics.
fn mapping(path: &Path, whose: &str) -> Result<Vec<(String, Value)>, Outcome> {
    let refused = |what: &str| failed(&format!("{whose} topics.yaml {what}"));
    let bytes =
        std::fs::read(path).map_err(|error| refused(&format!("cannot be read: {error}")))?;
    let text = String::from_utf8(bytes).map_err(|_| refused("is not valid UTF-8"))?;
    let text = py::universal_newlines(text.strip_prefix('\u{feff}').unwrap_or(&text));
    match yaml::load(&text, Profile::Hub) {
        Ok(Value::Null) => Ok(Vec::new()),
        Ok(Value::Map(pairs)) => pairs
            .into_iter()
            .map(|(key, value)| match key {
                Value::Str(id) => Ok((id, value)),
                _ => Err(refused("has a topic id that is not text; quote it")),
            })
            .collect(),
        Ok(_) => Err(refused("must be a mapping of topic ids")),
        Err(error) => Err(refused(&format!("is unusable: {error}"))),
    }
}

/// The entry with every mapping's keys sorted (`safe_dump` sorts them, and order does not matter to `==`).
fn sorted(value: &Value) -> Value {
    match value {
        Value::List(items) => Value::List(items.iter().map(sorted).collect()),
        Value::Map(pairs) => {
            let mut keyed: Vec<(Value, Value)> = pairs
                .iter()
                .map(|(key, item)| (key.clone(), sorted(item)))
                .collect();
            keyed.sort_by(|a, b| match (&a.0, &b.0) {
                (Value::Str(a), Value::Str(b)) => a.cmp(b),
                _ => std::cmp::Ordering::Equal,
            });
            Value::Map(keyed)
        }
        other => other.clone(),
    }
}

/// The text of one added topic: `safe_dump({id: entry}, default_flow_style=True, width=10**6).strip()[1:-1]`.
fn line(id: &str, entry: Value) -> Result<String, Outcome> {
    let wrapped = Value::Map(vec![(Value::Str(id.to_owned()), entry)]);
    yaml::dump(&wrapped, Layout::Flow)
        .ok()
        .and_then(|dumped| {
            let inner = dumped.trim().strip_prefix('{')?.strip_suffix('}')?;
            Some(format!("{inner}\n"))
        })
        .ok_or_else(|| failed(&format!("the source topic {id} cannot be written as YAML")))
}

/// The union of `<src>/topics.yaml` into `<dest>/topics.yaml`; empty when the source has none (or a link).
///
/// # Errors
/// The refusal of a `topics.yaml` that cannot be used.
pub(super) fn union(src: &Path, dest: &Path) -> Result<Union, Outcome> {
    let theirs_path = src.join("topics.yaml");
    if files::is_link(&theirs_path) || !theirs_path.is_file() {
        return Ok(Union::default());
    }
    let theirs = mapping(&theirs_path, "the source's")?;
    let mine_path = dest.join("topics.yaml");
    if files::is_link(&mine_path) || !mine_path.is_file() {
        return Err(failed("topics.yaml is missing"));
    }
    let mine = mapping(&mine_path, "the store's")?;
    let mut out = Union::default();
    for (id, entry) in theirs {
        let entry = sorted(&entry);
        match mine.iter().find(|(known, _)| *known == id) {
            None => {
                out.text.push_str(&line(&id, entry)?);
                out.added.push(id);
            }
            Some((_, own)) => {
                if sorted(own) != entry {
                    out.kept.push(id);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::union;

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
