//! The topic tree of a store (`topics.yaml`): `note_files.load_topics`, `ancestors` and `descendants`, for the
//! commands that filter notes by topic.

use super::discover::{NOT_UTF8, read_text};
use super::meta::get;
use crate::files;
use crate::yaml::{self, Profile, Value};
use std::collections::HashSet;
use std::path::Path;

/// Why the topics could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopicsError {
    /// Python raises `FrontmatterError` with this message.
    Message(String),
    /// A case this port does not reproduce (YAML errors carry PyYAML's wording; a key that is not a string).
    Unsupported,
}

/// The topic ids with their parent (`None` when it has none or it is not a string), in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Topics(Vec<Topic>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Topic {
    id: String,
    parent: Option<String>,
    /// A mapping entry with no `parent` key: a domain (`root_topics`).
    domain: bool,
}

impl Topics {
    /// Reads `<root>/topics.yaml`.
    ///
    /// # Errors
    /// [`TopicsError`]: the file is missing, not UTF-8 or not a mapping, or a case left to Python.
    pub fn load(root: &Path) -> Result<Self, TopicsError> {
        Self::read(root, true)
    }

    /// Like [`Topics::load`], but an id that is not text is left out: Python keeps it as a key no topic matches,
    /// which is all the commands that never list the ids (`due`) can see of it.
    ///
    /// # Errors
    /// As [`Topics::load`], except for the non-text ids.
    pub fn load_ignoring_odd_ids(root: &Path) -> Result<Self, TopicsError> {
        Self::read(root, false)
    }

    fn read(root: &Path, strict: bool) -> Result<Self, TopicsError> {
        let path = root.join("topics.yaml");
        if !files::is_file(&path) {
            return Err(TopicsError::Message("topics.yaml is missing".into()));
        }
        let text = read_text(&path).map_err(|error| {
            if error == NOT_UTF8 {
                TopicsError::Message(error)
            } else {
                TopicsError::Unsupported
            }
        })?;
        Self::parse(&text, strict)
    }

    #[cfg(test)]
    pub(super) fn from_text(text: &str) -> Result<Self, TopicsError> {
        Self::parse(text, true)
    }

    fn parse(text: &str, strict: bool) -> Result<Self, TopicsError> {
        match yaml::load(text, Profile::Hub) {
            Ok(Value::Map(pairs)) => {
                let mut topics = Vec::new();
                for (key, entry) in pairs {
                    match key {
                        Value::Str(id) => {
                            let parent = match get(&entry, "parent") {
                                Some(Value::Str(parent)) => Some(parent.clone()),
                                _ => None,
                            };
                            let domain =
                                matches!(&entry, Value::Map(_)) && get(&entry, "parent").is_none();
                            topics.push(Topic { id, parent, domain });
                        }
                        _ if strict => return Err(TopicsError::Unsupported),
                        _ => {}
                    }
                }
                Ok(Self(topics))
            }
            Ok(_) => Err(TopicsError::Message(
                "topics.yaml must be a mapping of topic ids".into(),
            )),
            Err(_) => Err(TopicsError::Unsupported),
        }
    }

    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|topic| topic.id == id)
    }

    /// The domains: ids whose entry is a mapping without a `parent` key, in file order.
    pub fn domains(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|topic| topic.domain)
            .map(|topic| topic.id.as_str())
    }

    /// The ids, in file order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|topic| topic.id.as_str())
    }

    pub(super) fn parent(&self, id: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|topic| topic.id == id)
            .and_then(|topic| topic.parent.as_deref())
    }

    /// Known parents of `id`, nearest first; an unknown parent and a cycle end the walk and are not included.
    pub(super) fn ancestors(&self, id: &str) -> Vec<&str> {
        let mut found: Vec<&str> = Vec::new();
        let mut current = self.parent(id);
        while let Some(parent) = current {
            if !self.contains(parent) || parent == id || found.contains(&parent) {
                break;
            }
            found.push(parent);
            current = self.parent(parent);
        }
        found
    }

    /// The last known ancestor of `id`, or `id` itself when it has none (`root_of`).
    #[must_use]
    pub fn root_of<'a>(&'a self, id: &'a str) -> &'a str {
        self.ancestors(id).last().copied().unwrap_or(id)
    }

    /// `leaf_topics`: the topics of `listed` that no other listed topic descends from, in their order.
    #[must_use]
    pub fn leaves<'a>(&self, listed: &[&'a str]) -> Vec<&'a str> {
        listed
            .iter()
            .copied()
            .filter(|topic| {
                !listed
                    .iter()
                    .any(|other| other != topic && self.ancestors(other).contains(topic))
            })
            .collect()
    }

    /// `id` plus every topic that has it as an ancestor.
    #[must_use]
    pub fn descendants<'a>(&'a self, id: &'a str) -> HashSet<&'a str> {
        let mut found: HashSet<&str> = self
            .ids()
            .filter(|topic| self.ancestors(topic).contains(&id))
            .collect();
        found.insert(id);
        found
    }
}

/// `_unknown_topic_message`: what to try instead of an id that does not exist. `None` for a topic with a character
/// outside ASCII, where Python's `lower()` is not reproduced.
#[must_use]
pub fn unknown_topic_message(topic: &str, known: &Topics) -> Option<String> {
    if !topic.is_ascii() {
        return None;
    }
    let lower = topic.to_ascii_lowercase();
    let words: HashSet<&str> = lower.split('-').collect();
    let mut close: Vec<&str> = known
        .ids()
        .filter(|id| id.split('-').any(|w| words.contains(w)) || id.contains(lower.as_str()))
        .collect();
    close.sort_by(|a, b| files::code_points(a).cmp(files::code_points(b)));
    let hint = if close.is_empty() {
        String::new()
    } else {
        format!("close ids: {}; ", close.join(", "))
    };
    Some(format!(
        "unknown topic {topic}: {hint}for free text use: mem search \"{}\" (ids: topics.yaml)",
        topic.replace('-', " ")
    ))
}
