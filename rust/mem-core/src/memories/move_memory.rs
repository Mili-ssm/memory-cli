//! `mem move` (`commands/memory/moves.py::cmd_move`, `memories/move.py::move_memory`): copy a live project memory
//! to the parent project or a registered child project and mark the source as moved. The memory, the lock, the
//! order of the writes (the copy, the log line, the mark), the registry refresh and the usage line are the shared
//! handle-based command (`command::act`); here is the target and what changes in the record.
//!
//! Native for a project whose memories sit in its local `.memory/` or in a folder of the store, moving to the
//! parent or a registered child. Python's refusals are worded here: a target that is no parent or child, a memory
//! folder it refuses, a linked project moving to a local folder, a record already at the target. A copy an
//! interrupted move left, a linked child whose folder is missing and a message that names a folder Python shows
//! from the project go to Python before any write.

pub(in crate::memories) mod target;

use super::command::act::{Call, Command, Effect, Plan, run as act};
use super::command::scope::Naming;
use super::command::{Outcome, defer_unported, refuse, scope};
use super::{Memory, Scope};
use crate::memories::load;
use crate::yaml::Value;
use std::path::Path;
use target::{Target, reference, refusal, relative_path, resolve_target};

const COMMAND: Command = Command {
    name: "move",
    action: None,
    // the dead source is refused in the plan, after the scope is known to be the project's
    refuses_moved: false,
    takes_approval: false,
    undoes_failure: false,
    naming: Naming::ProjectOnly,
};

/// `move_memory`'s look at the record already at the target: the refusal Python words for it, or the hand-over for a
/// copy an interrupted move left (which Python only marks the source for).
fn taken(call: &Call, (here, root): (&Path, &Path), copy: &Path, handle: &str) -> Outcome {
    let (Some(came_from), Some(there)) = (reference(here, root, handle), relative_path(root, here))
    else {
        return Outcome::unported("a project path that is not plain");
    };
    let held = load::read(copy, Scope::Project, handle);
    let message = if held.moved_from.is_none()
        && held.moved_to.as_deref() == Some(came_from.as_str())
    {
        format!(
            "m:{handle} in {there} is the original of this move: bring it back with mem restore m:{handle} (from either side)"
        )
    } else if held.moved_from.as_deref() != Some(came_from.as_str()) {
        format!("m:{handle} already exists in {there}: not overwritten")
    } else {
        return Outcome::unported("a copy an interrupted move left");
    };
    refusal(call.env, message, &[here, root])
}

fn plan(call: &Call, memory: &Memory, to: &str) -> Result<Plan, Outcome> {
    if memory.scope != Scope::Project {
        return defer_unported("a global memory");
    }
    let handle = &memory.handle;
    if let Some(refused) = scope::moved(memory) {
        return Err(refused);
    }
    if memory.superseded_by.is_some() {
        return Err(refuse(&format!(
            "m:{handle} is superseded: only a live memory moves"
        )));
    }
    let Target { here, root, folder } = resolve_target(call, memory, to)?;
    let copy = folder.join(format!("{handle}.md"));
    if std::fs::symlink_metadata(&copy).is_ok() {
        return Err(taken(call, (&here, &root), &copy, handle));
    }
    let (Some(came_from), Some(moved_to), Some(shown)) = (
        reference(&here, &root, handle),
        reference(&root, &here, handle),
        relative_path(&root, &here),
    ) else {
        return defer_unported("a project path that is not plain");
    };
    let text = |value: &str| Some(Value::Str(value.to_owned()));
    Ok(Plan {
        effects: vec![
            Effect::Copy {
                target: copy,
                came_from,
            },
            Effect::LogBefore("move"),
            Effect::Update(vec![
                ("status".to_owned(), text("superseded")),
                ("superseded_by".to_owned(), text(&format!("m:{handle}"))),
                ("moved_to".to_owned(), text(&moved_to)),
                (
                    "moved_on".to_owned(),
                    Some(Value::Date(call.today.to_owned())),
                ),
            ]),
        ],
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!("m:{handle}\tmoved to {shown}")],
    })
}

/// `mem move HANDLE --to parent|CHILD`. Nothing is written, and no lock is taken, when the answer is
/// [`Outcome::Defer`].
#[must_use]
pub fn move_memory(call: &Call, to: &str) -> Outcome {
    act(call, &COMMAND, |memory| plan(call, memory, to))
}
