//! `mem synthesis split` (`commands/split.py`): `--status` (`split_transaction.split_status`), `--candidate PART
//! TOPIC` (`split_plan.candidate_input`), `--preview FILE`, `--apply FILE [--group ID]` and `--undo GROUP`.
//!
//! These forms answer Python's refusals with exit 2: the part (`_section_ref`, one unique non-summary section), a
//! synthesis that does not load, no such candidate, several or an occupied destination, a proposal file that cannot
//! be opened or read as UTF-8 or has the wrong shape, a stale snapshot, a child heading that cannot exist, empty
//! bodies, a secret or forbidden term, sources that miss a moved note, the conflicts, the pending recovery, the used
//! group and a held lock under the lock, and an unknown, damaged, already undone or since-changed group.
//!
//! Each remaining [`Outcome::Defer`] names its reason where it is returned; the groups are:
//! - texts Python words with paths, figures or validator problems (conservation, an invalid original part, a part
//!   that does not validate after its link, a `##` heading in a text);
//! - JSON Python words itself (syntax errors, `NaN`, deep nesting) and file names it prints differently;
//! - stores this port reads differently (a link on a path read, a carriage return, a byte order mark, a heading
//!   with an accent, a YAML error).
mod apply;
mod candidate;
pub(super) mod find;
mod prepare;
mod proposal;
mod receipt;
mod status;
mod undo;

pub use self::apply::{
    Request as SplitApplyRequest, apply as split_apply, preview as split_preview,
};
pub use self::candidate::candidate;
pub use self::status::status;
pub use self::undo::undo;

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

/// Python's exit 2: `mem: MESSAGE` on standard error.
fn refusal<T>(message: &str) -> Result<T, Outcome> {
    Err(done(String::new(), format!("mem: {message}\n"), 2))
}
