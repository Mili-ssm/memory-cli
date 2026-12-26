//! `mem memories` and `mem rules`, the read-only listings (`commands/memory/listing.py`).
//!
//! Read, decide, print: the memories of the asked scope, then the pure text of the listing. A memory file that cannot
//! be read is left out with a warning on stderr. Only `--read` writes.

mod memories;
mod rules;
mod stats;
mod unread;

pub use memories::{Call as MemoriesCall, Options as MemoriesOptions, Shape, Which, memories};
pub use rules::{Call as RulesCall, More, rules};
pub use stats::{Call as StatsCall, memory_line};
pub use unread::{Call as UnreadCall, rules_unread};

use super::search::shown_from;
use super::{Memory, Outcome};
use crate::config::Env;
use std::fmt::Write as _;
use std::path::Path;

/// One line on stderr per memory file that cannot be read: a listing leaves it out. The path is shown relative to the
/// `project` root, the store or the home, which is never spelled out.
pub(in crate::memories) fn skipped<'a>(
    env: &Env,
    project: Option<&Path>,
    loaded: impl IntoIterator<Item = &'a Memory>,
) -> String {
    let mut out = String::new();
    for memory in loaded {
        if let (Some(error), Some(path)) = (&memory.error, &memory.path) {
            let _ = writeln!(
                out,
                "mem: skipped {}: {error}",
                shown_from(path, project, env)
            );
        }
    }
    out
}

/// `outcome` with `warnings` ahead of what it prints on stderr.
fn warned(mut outcome: Outcome, warnings: &str) -> Outcome {
    if let Outcome::Done { stderr, .. } = &mut outcome {
        stderr.insert_str(0, warnings);
    }
    outcome
}
