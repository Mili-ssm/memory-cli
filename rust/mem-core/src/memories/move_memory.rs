//! `mem move` (`commands/memory/moves.py::cmd_move`, `memories/move.py::move_memory`): copy a live project memory
//! to the parent project or a registered child project and mark the source as moved. The memory, the lock, the
//! order of the writes (the copy, the log line, the mark), the registry refresh and the usage line are the shared
//! handle-based command (`command::act`); here is the target and what changes in the record.
//!
//! A target that is no parent or child or cannot be reached, a memory folder that is not a plain one, a linked
//! project moving to a local folder and another record already at the target are refused before any write. The
//! copy an interrupted move left is not written again: only the source is marked.

pub(in crate::memories) mod target;

use super::command::act::{Call, Command, Effect, Plan, run as act};
use super::command::scope::Naming;
use super::command::{Outcome, refuse, scope};
use super::{Memory, Scope};
use crate::files::MAX_FILE_BYTES;
use crate::frontmatter;
use crate::memories::load;
use crate::platform::safe_io::read_text_bounded;
use crate::yaml::{self, Profile, Value};
use std::path::Path;
use target::{Target, no_relative, reference, refusal, relative_path, resolve_target};

const COMMAND: Command = Command {
    name: "move",
    action: None,
    // the dead source is refused in the plan, after the scope is known to be the project's
    refuses_moved: false,
    takes_approval: false,
    undoes_failure: false,
    naming: Naming::ProjectOnly,
};

/// The frontmatter without the keys the move adds, and the body: what a copy an interrupted move left must
/// still share with its source (`move._content`).
fn content(path: &Path) -> Option<(Vec<(Value, Value)>, String)> {
    let text = read_text_bounded(path, MAX_FILE_BYTES, false).ok()?;
    let parts = frontmatter::split(&text)?;
    let Ok(Value::Map(mut meta)) = yaml::load(&parts.head(), Profile::Safe) else {
        return None;
    };
    meta.retain(
        |(key, _)| !matches!(key, Value::Str(key) if key == "moved_from" || key == "moved_on"),
    );
    Some((meta, parts.body.replace("\r\n", "\n")))
}

/// `move_memory`'s look at the record already at the target: `Ok` for the copy an interrupted move left (only the
/// source is left to mark), else the refusal.
fn interrupted(
    call: &Call,
    (here, root): (&Path, &Path),
    copy: &Path,
    memory: &Memory,
) -> Result<(), Outcome> {
    let handle = &memory.handle;
    let (Some(came_from), Some(there)) = (reference(here, root, handle), relative_path(root, here))
    else {
        return Err(no_relative(root, here));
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
        let source = memory.path.as_deref().and_then(content);
        match content(copy) {
            Some(left) if Some(&left) == source.as_ref() => return Ok(()),
            _ => format!(
                "m:{handle} changed in this project since the interrupted move to {there}: not moved again, compare both copies"
            ),
        }
    };
    Err(refusal(call.env, &message, &[here, root]))
}

fn plan(call: &Call, memory: &Memory, to: &str) -> Result<Plan, Outcome> {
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
    let left = std::fs::symlink_metadata(&copy).is_ok();
    if left {
        interrupted(call, (&here, &root), &copy, memory)?;
    }
    let (Some(came_from), Some(moved_to), Some(shown)) = (
        reference(&here, &root, handle),
        reference(&root, &here, handle),
        relative_path(&root, &here),
    ) else {
        return Err(no_relative(&root, &here));
    };
    let text = |value: &str| Some(Value::Str(value.to_owned()));
    let mut effects = Vec::new();
    if !left {
        effects.push(Effect::Copy {
            target: copy,
            came_from,
        });
    }
    effects.extend([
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
    ]);
    Ok(Plan {
        effects,
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!("m:{handle}\tmoved to {shown}")],
    })
}

/// `mem move HANDLE --to parent|CHILD`.
#[must_use]
pub fn move_memory(call: &Call, to: &str) -> Outcome {
    act(call, &COMMAND, |memory| plan(call, memory, to))
}
