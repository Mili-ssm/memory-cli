//! `mem __session-rules`: a hidden, test-only entry for the differential test (`tests/parity/test_session_rules.py`).
//! It prints the canonical JSON of what session start takes from the rules engine: the block's lines, its numbers and
//! the "Got worse" lines. Not in `--help`, not a supported command.
//!
//! ```text
//! mem __session-rules [--project ROOT] [--global DIR]
//! ```
//!
//! `ROOT` is a project whose memories are its `.memory/` folder, marked `from repository` as session start marks them
//! (git failing marks nothing). The day and the environment (`MEM_LOADED_RULES`, `MEM_RULES_LAYOUT`, the data
//! folder) are the process's.

use mem_core::config::{Env, today};
use mem_core::files::escape_json;
use mem_core::memories::rules::start;
use mem_core::memories::search::marks_at_start;
use mem_core::memories::{PROJECT_DIR, Scope, load_memories};
use serde_json::json;
use std::ffi::OsString;
use std::path::PathBuf;

/// The command word of the entry.
pub(crate) const COMMAND: &str = "__session-rules";

const USAGE: &str = "usage: mem __session-rules [--project ROOT] [--global DIR]";

fn parse(args: &[OsString]) -> Option<(Option<PathBuf>, Option<PathBuf>)> {
    let (mut project, mut global) = (None, None);
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--project" => project = Some(PathBuf::from(words.next()?)),
            "--global" => global = Some(PathBuf::from(words.next()?)),
            _ => return None,
        }
    }
    Some((project, global))
}

/// Runs `__session-rules` with the arguments after the command word and returns the exit code.
pub(crate) fn run(args: &[OsString]) -> i32 {
    let Some((project, global)) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let env = Env::from_process();
    let mut mine = project
        .as_deref()
        .map(|root| load_memories(&root.join(PROJECT_DIR), Scope::Project))
        .unwrap_or_default();
    if let Some(root) = project.as_deref() {
        let marks = marks_at_start(root, true);
        for memory in mine.iter_mut().filter(|m| marks.marks(&m.handle)) {
            memory.mark_repository();
        }
    }
    let others = global
        .as_deref()
        .map(|folder| load_memories(folder, Scope::Global))
        .unwrap_or_default();
    let output = match start(&mine, &others, &today(&env), &env) {
        Err(why) => json!({"unsupported": why.0}),
        Ok(found) => json!({
            "unsupported": null,
            "lines": found.lines,
            "stats": {
                "rules": found.stats.rules,
                "rules_left": found.stats.rules_left,
                "rules_chars": found.stats.rules_chars,
            },
            "worse": found.worse,
        }),
    };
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
    fn flags_take_a_folder_and_nothing_else_is_known() {
        assert_eq!(parse(&args(&[])), Some((None, None)));
        let found = parse(&args(&["--project", "p", "--global", "g"])).expect("parsed");
        assert_eq!(found.0.as_deref(), Some(std::path::Path::new("p")));
        assert!(parse(&args(&["--project"])).is_none());
        assert!(parse(&args(&["--other"])).is_none());
    }
}
