//! `mem synthesis split` (`commands/split.py`), the forms that only read: `--status` (`split_transaction.split_status`)
//! and `--candidate PART TOPIC` (`split_plan.candidate_input`).
//!
//! Neither writes. Every refusal of Python's, every store this port reads differently (a link on a path it
//! reads, a receipt to check, a file that does not load cleanly) is [`Outcome::Defer`]: Python answers. `--preview`,
//! `--apply`, `--undo`, `--recover` and `--group` are not here.

mod candidate;
pub(super) mod find;
mod status;

pub use self::candidate::candidate;
pub use self::status::status;

use crate::files;
use crate::memories::{Outcome, done};
use std::path::Path;

/// The one line a form prints.
fn reply(line: &str) -> Outcome {
    done(format!("{line}\n"), String::new(), 0)
}

/// `safe_io.refuse_symlink_chain(root, root/parts...)` finds nothing: no component below `root` is a link.
fn no_links(root: &Path, parts: &[&str]) -> bool {
    let mut current = root.to_path_buf();
    parts.iter().all(|part| {
        current.push(part);
        !files::is_link(&current)
    })
}
