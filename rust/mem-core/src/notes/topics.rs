//! The topic tree of a store (`topics.yaml`): `note_files.load_topics`, `ancestors` and `descendants`, for the
//! commands that filter notes by topic.

use super::discover::read_text;
use super::meta::get;
use crate::files;
use crate::yaml::{self, Profile, Value, python::str_of};
use std::collections::HashSet;
use std::path::Path;

/// Why the topics could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopicsError {
    /// The message to print.
    Message(String),
}

/// A [`TopicsError`] with the line of `topics.yaml` Python reports it at (`FrontmatterError.line`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicsFailure {
    pub error: TopicsError,
    pub line: usize,
}

impl From<TopicsFailure> for TopicsError {
    fn from(failure: TopicsFailure) -> Self {
        failure.error
    }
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
    /// [`TopicsError`]: the file is missing, cannot be read, is not a YAML mapping, or holds an id that is not text.
    pub fn load(root: &Path) -> Result<Self, TopicsError> {
        Self::read(root, true).map_err(|failure| failure.error)
    }

    /// For a listing that goes on without topics: none when `topics.yaml` is missing or cannot be used, and the line
    /// for standard error that says it cannot (empty otherwise).
    #[must_use]
    pub fn load_or_warn(root: &Path) -> (Self, String) {
        match Self::load(root) {
            Ok(known) => (known, String::new()),
            Err(_) if !root.join("topics.yaml").exists() => (Self::default(), String::new()),
            Err(TopicsError::Message(message)) => (
                Self::default(),
                format!("mem: listed without the topic tree: {message}\n"),
            ),
        }
    }

    /// Like [`Topics::load`], with the line of the file the problem is at.
    ///
    /// # Errors
    /// As [`Topics::load`].
    pub fn load_worded(root: &Path) -> Result<Self, TopicsFailure> {
        Self::read(root, true)
    }

    /// Like [`Topics::load`], but an id that is not text is left out: Python keeps it as a key no topic matches,
    /// which is all the commands that never list the ids (`due`) can see of it.
    ///
    /// # Errors
    /// As [`Topics::load`], except for the non-text ids.
    pub fn load_ignoring_odd_ids(root: &Path) -> Result<Self, TopicsError> {
        Self::read(root, false).map_err(|failure| failure.error)
    }

    fn read(root: &Path, strict: bool) -> Result<Self, TopicsFailure> {
        let path = root.join("topics.yaml");
        let first_line = |error| TopicsFailure { error, line: 1 };
        if !files::is_file(&path) {
            return Err(first_line(TopicsError::Message(
                "topics.yaml is missing".into(),
            )));
        }
        let text = read_text(&path).map_err(|error| first_line(TopicsError::Message(error)))?;
        Self::parse(&text, strict)
    }

    #[cfg(test)]
    pub(super) fn from_text(text: &str) -> Result<Self, TopicsError> {
        Self::parse(text, true).map_err(|failure| failure.error)
    }

    fn parse(text: &str, strict: bool) -> Result<Self, TopicsFailure> {
        let first_line = |error| TopicsFailure { error, line: 1 };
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
                        key if strict => {
                            return Err(first_line(TopicsError::Message(format!(
                                "the topic id {} in topics.yaml is not text: put it in quotes",
                                str_of(&key)
                            ))));
                        }
                        _ => {}
                    }
                }
                Ok(Self(topics))
            }
            Ok(_) => Err(first_line(TopicsError::Message(
                "topics.yaml must be a mapping of topic ids".into(),
            ))),
            // `_yaml_problem` with the file's first line being line 1
            Err(error) => {
                let (problem, line) = super::discover::worded(text, &error)
                    .unwrap_or_else(|| (error.to_string(), error.line()));
                Err(TopicsFailure {
                    error: TopicsError::Message(format!("invalid YAML in topics.yaml: {problem}")),
                    line: line.map_or(1, |line| line + 1),
                })
            }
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

/// `_unknown_topic_message`: what to try instead of an id that does not exist.
#[must_use]
pub fn unknown_topic_message(topic: &str, known: &Topics) -> String {
    let lower = topic.to_lowercase();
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
    format!(
        "unknown topic {topic}: {hint}for free text use: mem search \"{}\" (ids: topics.yaml)",
        topic.replace('-', " ")
    )
}
