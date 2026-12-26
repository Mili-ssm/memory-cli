//! `mem promote` (`commands/memory/moves.py::cmd_promote`): print the draft of a general lesson from the memories
//! named, or with `--no` / `--done` mark each as not to be promoted, or promoted (to the global memory `--to`).
//! The marks go one memory after the other as `_act` makes them (the shared handle-based command,
//! `command::act`); this file holds the checks of the options and what changes in the record.

use super::command::act::{Call, Command, Effect, Plan, read_each, run_each};
use super::command::scope::Naming;
use super::command::{Outcome, done, refuse};
use super::search::{Folders, unresolved};
use super::{Memory, Scope, load_memories};
use crate::py::squash;
use crate::yaml::Value;

/// The options and handles of a call.
pub struct Options<'a> {
    pub no: bool,
    pub done: bool,
    /// `--to`: the global memory the lessons were promoted to.
    pub to: Option<&'a str>,
    /// The handles as typed, with or without `m:`.
    pub handles: &'a [&'a str],
}

const COMMAND: Command = Command {
    name: "promote",
    action: None,
    refuses_moved: true,
    takes_approval: false,
    undoes_failure: false,
    naming: Naming::Plain,
};

fn bare(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

/// The handles with a name given twice (with or without `m:`) kept once, so its record is marked once.
fn once<'a>(handles: &[&'a str]) -> Vec<&'a str> {
    let mut kept: Vec<&str> = Vec::new();
    for handle in handles {
        if !kept.iter().any(|seen| bare(seen) == bare(handle)) {
            kept.push(handle);
        }
    }
    kept
}

/// `_global_memory_exists`: a readable global memory has this handle.
fn global_holds(call: &Call, name: &str) -> Result<bool, Outcome> {
    let folders = Folders::new(call.env, call.sandboxed).map_err(|why| unresolved(&why))?;
    match folders.memories_root(call.store) {
        Ok(Some(folder)) => Ok(load_memories(&folder, Scope::Global)
            .iter()
            .any(|m| m.handle == name && m.error.is_none())),
        Ok(None) => Ok(false),
        Err(why) => Err(unresolved(&why)),
    }
}

/// The checks `cmd_promote` makes before it looks at a handle.
fn options_refused(call: &Call, options: &Options) -> Result<(), Outcome> {
    let to = options.to.filter(|to| !to.is_empty());
    let Some(to) = to else {
        return Ok(());
    };
    if !options.done {
        return Err(refuse("--to goes with --done."));
    }
    if global_holds(call, bare(to))? {
        Ok(())
    } else {
        Err(refuse(&format!("--to names no global memory: {to}")))
    }
}

/// `_promote_mark` for one memory: the log line, then one write of the mark (and of the global memory it went to).
fn mark(memory: &Memory, options: &Options) -> Plan {
    let (value, text) = if options.no {
        ("no", "not to be promoted")
    } else {
        ("done", "promoted")
    };
    let mut changes = vec![("promote".to_owned(), Some(Value::Str(value.to_owned())))];
    if let Some(to) = options.to.filter(|to| !to.is_empty()) {
        changes.push(("general".to_owned(), Some(Value::Str(bare(to).to_owned()))));
    }
    Plan {
        effects: vec![Effect::LogBefore("promote"), Effect::Update(changes)],
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!("m:{}\t{text}", memory.handle)],
    }
}

/// `_promote_draft`: the lessons to rewrite as one general lesson, and the command that records the promotion.
fn draft(memories: &[Memory]) -> Outcome {
    let mut lines =
        vec!["Draft for: mem remember --global --kind lesson --claim \"\u{2026}\"".to_owned()];
    for memory in memories {
        lines.push(format!("m:{}\t{}", memory.handle, squash(&memory.claim)));
        if let Some(context) = memory.context.as_deref().filter(|c| !c.is_empty()) {
            lines.push(format!("  context: {}", squash(context)));
        }
    }
    lines.push(
        "Rewrite the claim in general terms, with no name of a project, system, client or person, \
         before you run it; then run: mem promote --done <h>"
            .to_owned(),
    );
    done(lines.join("\n") + "\n", String::new(), 0)
}

/// `mem promote`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`]. `call.handle`
/// is not read.
#[must_use]
pub fn promote(call: &Call, options: &Options) -> Outcome {
    let first = || options_refused(call, options);
    if options.no || options.done {
        let handles = once(options.handles);
        run_each(call, &COMMAND, &handles, &first, |memory| {
            Ok(mark(memory, options))
        })
    } else {
        read_each(call, &COMMAND, options.handles, &first, |memories| {
            draft(&memories)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{draft, once};
    use crate::memories::command::Outcome;
    use crate::memories::{Scope, parse_text};

    #[test]
    fn a_handle_with_and_without_its_prefix_is_kept_once() {
        assert_eq!(once(&["a", "b", "m:a"]), ["a", "b"]);
        assert_eq!(once(&["a", "b", "m:c"]), ["a", "b", "m:c"]);
    }

    #[test]
    fn the_draft_squashes_the_claim_and_the_context() {
        let text = "---\nkind: lesson\nclaim: 'A   spaced\tclaim '\ncreated: 2026-11-01\nobserved: 3\nstatus: active\ncontext: 'two   words'\n---\nBody\n";
        let memory = parse_text(Scope::Project, "a", text);
        let Outcome::Done { stdout, code, .. } = draft(&[memory]) else {
            panic!("a draft is an answer");
        };
        assert_eq!(code, 0);
        assert!(stdout.contains("m:a\tA spaced claim\n  context: two words\n"));
        assert!(
            stdout.starts_with(
                "Draft for: mem remember --global --kind lesson --claim \"\u{2026}\"\n"
            )
        );
    }
}
