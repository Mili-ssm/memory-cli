//! `mem check`: the rules a store must keep (`notes/check.py`: `check`, the rule catalog). Read only. Each rule is a
//! function from the notes and topics to the problems it finds; `check` runs them all and sorts the result.
//!
//! Two things are left to Python by a precondition tested first: the requirements rule when
//! `docs/requirements.md` exists, and the synthesis rule when a synthesis does not load cleanly or a section of it
//! holds a problem (only a store whose syntheses are clean is judged here); and (inside the others) any text
//! Python words itself (a duplicate key or an error libyaml words differently in a note, a name that is not UTF-8,
//! a first author that is not ASCII). Other YAML errors of a note are worded as PyYAML's `problem` and line.

pub(super) mod fields;
mod layout;
pub(in crate::notes) mod links;
mod references;
mod schema;
pub(in crate::notes) mod scope;
mod topics;
mod tree;

pub(in crate::notes) use self::fields::authors_ok;
pub(in crate::notes) use self::layout::{
    is_knowledge_name, knowledge_name_problem, literature_name, name_fix,
};
pub(in crate::notes) use self::links::markdown_files;
pub(in crate::notes) use self::schema::{slug, starts_with_author};
use super::discover::discover_notes;
use super::index::stale_indexes;
use super::topics::{Topics, TopicsError, TopicsFailure};
use super::{Note, Stop};
use crate::files;
use std::fmt;
use std::path::Path;

/// One finding: `path:line: message`. Ordered as Python orders the tuple (path, line, message).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    pub path: String,
    pub line: usize,
    pub message: String,
}

impl Problem {
    pub(super) fn new(path: impl Into<String>, line: usize, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.path, self.line, self.message)
    }
}

/// What every rule reads.
pub(super) struct Context<'a> {
    pub root: &'a Path,
    pub notes: &'a [Note],
    /// `None` when `topics.yaml` is unusable: the rules that need the topics are skipped, as in Python.
    pub topics: Option<&'a Topics>,
}

/// 1-based line of a top-level `key:` inside the frontmatter, else 1 (`note.key_line`).
pub(super) fn key_line(text: &str, key: &str) -> usize {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first() != Some(&"---") {
        return 1;
    }
    for (i, line) in lines.iter().enumerate().skip(1) {
        if *line == "---" {
            break;
        }
        if starts_key(line, key) {
            return i + 1;
        }
    }
    1
}

/// `re.match(rf"{re.escape(key)}[ \t]*:", line)`.
pub(super) fn starts_key(line: &str, key: &str) -> bool {
    line.strip_prefix(key)
        .is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with(':'))
}

/// A name that Python reads as lone surrogates: its text is not reproduced.
fn has_stand_in(text: &str) -> bool {
    files::code_points(text).any(|c| (0xdc80..=0xdcff).contains(&c))
}

fn topics_problem(failure: TopicsFailure) -> Result<Problem, Stop> {
    match failure.error {
        TopicsError::Message(message) => Ok(Problem::new(
            "topics.yaml",
            failure.line,
            format!(
                "topics file unusable ({message}): restore topics.yaml as a mapping of topic ids"
            ),
        )),
        TopicsError::Unsupported => Err(Stop::Unsupported),
    }
}

/// The problems of the store at `root`, sorted and without repeats.
///
/// # Errors
/// [`Stop::Unsupported`] for a store with a case left to Python (see the module doc).
pub fn check(root: &Path) -> Result<Vec<Problem>, Stop> {
    let mut problems = Vec::new();
    let topics = match Topics::load_worded(root) {
        Ok(topics) => Some(topics),
        Err(error) => {
            problems.push(topics_problem(error)?);
            None
        }
    };
    let notes = discover_notes(root);
    let context = Context {
        root,
        notes: &notes,
        topics: topics.as_ref(),
    };
    layout::names(&context, &mut problems)?;
    layout::flat(&context, &mut problems)?;
    layout::domain(&context, &mut problems);
    schema::fields(&context, &mut problems)?;
    schema::consistency(&context, &mut problems)?;
    topics::used(&context, &mut problems);
    topics::file(&context, &mut problems)?;
    links::broken(&context, &mut problems)?;
    if let Some(topics) = context.topics {
        problems.extend(stale_indexes(root, &notes, topics)?);
    }
    references::placeholders(&context, &mut problems);
    tree::requirements_file(root, &mut problems)?;
    tree::file_size(&context, &mut problems)?;
    references::handles(&context, &mut problems);
    references::syntheses(&context, &mut problems)?;
    references::supersession(&context, &mut problems);
    tree::merge_leftovers(&context, &mut problems)?;
    problems.sort();
    problems.dedup();
    if problems.iter().any(|p| has_stand_in(&p.path)) {
        return Err(Stop::Unsupported);
    }
    Ok(problems)
}

/// Whether [`check`] judges the links of a note with this text as Python does: a store that `check` can judge stays
/// judged once a note with such a text is added to it.
pub(super) fn text_is_judged(text: &str) -> bool {
    links::text_is_judged(text)
}

/// [`check`] limited to the problems inside `paths` (hub-relative or absolute notes and folders); no path means
/// the whole store.
///
/// # Errors
/// [`Stop::Message`] with Python's text for a path that is not in the hub; [`Stop::Unsupported`] as [`check`].
pub fn check_scoped(root: &Path, paths: &[String]) -> Result<Vec<Problem>, Stop> {
    let scopes = scope::resolve(root, paths)?;
    let mut problems = check(root)?;
    problems.retain(|p| scope::contains(&scopes, &p.path));
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::{key_line, starts_key};

    #[test]
    fn a_key_line_is_a_top_level_key_inside_the_block() {
        let text = "---\ntitle: a\n  year: 1\nyear : 2\n---\nyear: 3\n";
        assert_eq!(key_line(text, "year"), 4);
        assert_eq!(key_line(text, "nothing"), 1);
        assert_eq!(key_line("no block\nyear: 1\n", "year"), 1);
        assert!(starts_key("a \t:", "a"));
        assert!(!starts_key("ab:", "a"));
    }
}
