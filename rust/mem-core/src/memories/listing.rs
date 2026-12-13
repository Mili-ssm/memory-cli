//! `mem memories` and `mem rules`, the read-only listings (`commands/memory/listing.py`).
//!
//! Read, decide, print: the memories of the asked scope, then the pure text of the listing. Everything Python words
//! in another way or reads further than this port does is the [`Outcome::Defer`] of the call, settled before
//! anything is printed: a memory file that cannot be read (Python names it on stderr), a location Python resolves
//! with side effects, the quarantine view, a project that is not registered. Nothing is written.

mod memories;
mod rules;
mod stats;
mod unread;

pub use memories::{Call as MemoriesCall, Options as MemoriesOptions, Shape, Which, memories};
pub use rules::{Call as RulesCall, More, rules};
pub use stats::{Call as StatsCall, memory_line};
pub use unread::{Call as UnreadCall, rules_unread};

use super::{Memory, Outcome, defer_byte_exact};

/// `Defer` when a loaded memory carries a read error: Python prints `mem: skipped <path>: <error>` for it.
fn no_read_errors(loaded: &[Memory]) -> Result<(), Outcome> {
    if loaded.iter().any(|m| m.error.is_some()) {
        return defer_byte_exact("a memory file that cannot be read: Python names it");
    }
    Ok(())
}
