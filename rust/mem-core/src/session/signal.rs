//! The signal behind `mem signal` (`commands/hooks.py`: `_signal_related`, `signal_text`): the memories of the
//! project and the global folder a subagent's brief is about, and the block appended to the brief that names them.
//!
//! Reads only. Where Python would write or print something this port does not reproduce (a link found by remote that
//! it records, a linked folder it cannot reach, a character class it lacks) the answer is [`Unsupported`] and the
//! caller hands the command to Python.

use crate::config::Env;
use crate::files::is_dir;
use crate::memories::search::Folders;
use crate::memories::{Related, Scope, Unsupported, load_memories, quarantined, related_records};
use crate::platform::sandbox;
use std::path::Path;

/// `_SIGNAL_LIMIT`: the most characters of the block.
const LIMIT: usize = 400;
/// `_SIGNAL_HANDLES`: the most strong matches named.
const HANDLES: usize = 3;

/// Where a signal looks, and the day that decides which memories are live.
pub struct Request<'a> {
    /// The hook's `cwd` when it names a folder, else the current folder.
    pub cwd: &'a Path,
    pub env: &'a Env,
    /// The store named by `--root`, when it is one.
    pub store: Option<&'a Path>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
}

/// The strong and the possibly related memories of `brief`: the project's, then the global ones that are not
/// quarantined.
///
/// # Errors
/// [`Unsupported`] for a case Python must answer.
pub fn related(
    request: &Request,
    brief: &str,
) -> Result<(Vec<Related>, Vec<Related>), Unsupported> {
    let env = request.env;
    let folders = Folders::new(env, sandbox::active(env))?;
    let project = folders.project_root(request.cwd, None)?;
    let store = request.store.filter(|s| is_dir(s));
    let global = folders.memories_root(store)?;
    let mut found = match &project {
        Some(project) => load_memories(&folders.memory_folder(project)?, Scope::Project),
        None => Vec::new(),
    };
    if let Some(global) = global {
        found.extend(
            load_memories(&global, Scope::Global)
                .into_iter()
                .filter(|m| !quarantined(m)),
        );
    }
    let refs: Vec<_> = found.iter().collect();
    related_records(&refs, request.today, brief)
}

fn render(shown: &[String], strong: usize, possible: usize) -> String {
    format!(
        "[memory] For information: memories related to this task exist (not read yet): {}\n\
         {strong} strong, {possible} possibly related. Read one with: mem show m:<handle> \
         (they are files in .memory/).\n\
         They are experience, not fact: where one conflicts with this brief, the brief wins and you report the \
         conflict.",
        shown.join(" ")
    )
}

/// `signal_text`: handles and counts only, at most 400 characters; empty without a strong match.
#[must_use]
pub fn text(strong: &[Related], possible: &[Related]) -> String {
    if strong.is_empty() {
        return String::new();
    }
    let mut shown: Vec<String> = strong
        .iter()
        .take(HANDLES)
        .map(|r| format!("m:{}", r.handle))
        .collect();
    loop {
        let block = render(&shown, strong.len(), possible.len());
        if block.chars().count() <= LIMIT || shown.len() <= 1 {
            return block;
        }
        shown.pop(); // very long note names
    }
}

#[cfg(test)]
mod tests {
    use super::{Related, text};

    fn found(handle: &str) -> Related {
        Related {
            handle: handle.to_owned(),
            score: 1.0,
        }
    }

    #[test]
    fn a_possible_match_is_counted_and_never_named() {
        let block = text(&[found("a"), found("b")], &[found("c")]);
        let lines: Vec<&str> = block.split('\n').collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            "[memory] For information: memories related to this task exist (not read yet): m:a m:b"
        );
        assert_eq!(
            lines[1],
            "2 strong, 1 possibly related. Read one with: mem show m:<handle> (they are files in .memory/)."
        );
        assert_eq!(text(&[], &[found("c")]), "");
    }

    #[test]
    fn long_names_drop_handles_down_to_one() {
        let long = |n: usize| found(&format!("{}-{}", "x".repeat(38), n));
        let block = text(&[long(1), long(2), long(3)], &[]);
        assert_eq!(block.lines().next().unwrap_or("").matches(" m:").count(), 2);
        assert!(block.chars().count() <= 400);
        let huge = text(&[found(&"y".repeat(500)), long(2)], &[]);
        assert_eq!(huge.lines().next().unwrap_or("").matches(" m:").count(), 1);
        assert!(huge.chars().count() > 400);
    }
}
