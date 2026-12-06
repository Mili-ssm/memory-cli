//! `mem __session-due`: a hidden, test-only entry for the differential test (`tests/parity/test_due_counts.py`). It
//! prints the canonical JSON of what session start takes from the curation queue: the due counts by label, whether
//! they are complete, and the "Curation due" line. Not in `--help`, not a supported command. (`__due-counts`, the
//! entry of `tests/parity/test_matching.py`, counts one folder's decisions without the session's state files.)
//!
//! ```text
//! mem __session-due [--project FOLDER] [--global DIR] [--no-passes] [--budget N]
//! ```
//!
//! `FOLDER` is the project's memory folder, as `session_index` takes it: its parent is the project root, whose git
//! marks its memories `from repository` as session start marks them (git failing marks nothing). `--no-passes` is
//! `passes=None`. The day, the host (`MEM_HOST`) and the state files (`MEM_DATA`) are the process's.

use mem_core::config::{Env, data_dir, today};
use mem_core::files::escape_json;
use mem_core::memories::rules::Unsupported;
use mem_core::memories::search::marks_at_start;
use mem_core::memories::{
    Attempts, Budget, Folder, Marks, Memory, PAIR_WORK, Passes, Scan, Scope, due_counts, due_line,
    load_memories,
};
use serde_json::json;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The command word of the entry.
pub(crate) const COMMAND: &str = "__session-due";

const USAGE: &str =
    "usage: mem __session-due [--project FOLDER] [--global DIR] [--no-passes] [--budget N]";

#[derive(Default)]
struct Args {
    project: Option<PathBuf>,
    global: Option<PathBuf>,
    no_passes: bool,
    budget: Option<i64>,
}

fn parse(args: &[OsString]) -> Option<Args> {
    let mut found = Args::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--project" => found.project = Some(PathBuf::from(words.next()?)),
            "--global" => found.global = Some(PathBuf::from(words.next()?)),
            "--no-passes" => found.no_passes = true,
            "--budget" => found.budget = Some(words.next()?.to_str()?.parse().ok()?),
            _ => return None,
        }
    }
    Some(found)
}

/// The project's memories, marked as session start marks them.
fn load_project(folder: &Path) -> Vec<Memory> {
    let mut loaded = load_memories(folder, Scope::Project);
    let root = folder.parent().filter(|p| !p.as_os_str().is_empty());
    let marks = marks_at_start(root.unwrap_or(Path::new(".")), true);
    for memory in loaded.iter_mut().filter(|m| marks.marks(&m.handle)) {
        memory.mark_repository();
    }
    loaded
}

fn folder<'a>(path: Option<&'a Path>, memories: Option<&'a [Memory]>) -> Option<Folder<'a>> {
    match (path, memories) {
        (Some(path), Some(memories)) => Some(Folder { path, memories }),
        _ => None,
    }
}

fn compute(args: &Args, env: &Env) -> Result<serde_json::Value, Unsupported> {
    let mine = args.project.as_deref().map(load_project);
    let others = args
        .global
        .as_deref()
        .map(|folder| load_memories(folder, Scope::Global));
    let passes = Passes::read(env)?;
    let marks = Marks::read(env)?;
    let attempts = Attempts::read(data_dir(env).as_deref())?;
    let day = today(env);
    let scan = Scan {
        today: &day,
        passes: (!args.no_passes).then_some(&passes),
        marks: &marks,
        attempts: &attempts,
    };
    let mut budget = Budget::new(args.budget.unwrap_or(PAIR_WORK));
    let due = due_counts(
        folder(args.project.as_deref(), mine.as_deref()),
        folder(args.global.as_deref(), others.as_deref()),
        &scan,
        &mut budget,
    )?;
    Ok(json!({
        "unsupported": null,
        "due": due.counts,
        "complete": due.complete,
        "line": due_line(&due, env.get_exact("MEM_HOST") == Some("codex")),
    }))
}

/// Runs `__session-due` with the arguments after the command word and returns the exit code.
pub(crate) fn run(args: &[OsString]) -> i32 {
    let Some(args) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let output =
        compute(&args, &Env::from_process()).unwrap_or_else(|why| json!({"unsupported": why.0}));
    println!("{}", escape_json(&output.to_string()));
    0
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn flags_are_known_and_two_take_a_value() {
        let found =
            parse(&args(&["--project", "p", "--no-passes", "--budget", "7"])).expect("parsed");
        assert_eq!((found.no_passes, found.budget), (true, Some(7)));
        assert!(parse(&args(&["--budget", "x"])).is_none());
        assert!(parse(&args(&["--other"])).is_none());
    }
}
