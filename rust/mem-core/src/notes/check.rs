//! `mem check`: the rules a store must keep (`notes/check.py`: `check`, the rule catalog). Read only. Each rule is a
//! function from the notes and topics to the problems it finds; `check` runs them all and sorts the result.
//!
//! A file or folder that cannot be read ends the check with a message; a name that is not UTF-8 is printed with `\u{FFFD}`.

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
use super::{Note, Problem, Stop};
use std::path::Path;

/// The stop for a folder that cannot be listed.
fn unread(dir: &Path, error: &std::io::Error) -> Stop {
    Stop::Message(format!("cannot read {}: {error}", dir.display()))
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

/// `path` with each byte that is not UTF-8 shown as `\u{FFFD}`.
fn printable(path: &str) -> String {
    path.chars()
        .map(|c| match crate::py::json::surrogate_of(c) {
            Some(_) => '\u{fffd}',
            None => c,
        })
        .collect()
}

fn topics_problem(failure: TopicsFailure) -> Problem {
    let TopicsError::Message(message) = failure.error;
    Problem::new(
        "topics.yaml",
        failure.line,
        format!("topics file unusable ({message}): restore topics.yaml as a mapping of topic ids"),
    )
}

/// The problems of the store at `root`, sorted and without repeats.
///
/// # Errors
/// [`Stop::Message`] for a file or folder that cannot be read.
pub fn check(root: &Path) -> Result<Vec<Problem>, Stop> {
    let mut problems = Vec::new();
    let topics = match Topics::load_worded(root) {
        Ok(topics) => Some(topics),
        Err(error) => {
            problems.push(topics_problem(error));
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
    topics::file(&context, &mut problems);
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
    for problem in &mut problems {
        problem.path = printable(&problem.path);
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
/// [`Stop::Message`] for a path that is not in the hub, and as [`check`].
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
