//! The hidden, test-only `__*` probe subcommands the differential tests in `tests/parity` call to compare this
//! binary with the Python engine. They are not in `--help` and not a supported surface; each module documents its
//! probe and names the test that uses it. Only `main.rs` reaches this module (`tests/architecture`).

use crate::cli::{Handled, OrDefer};
use std::ffi::OsString;

mod load_records;
mod match_entries;
mod remember_text;
mod scan;
mod search_memories;
mod search_rank;
mod session_due;
mod session_notices;
mod session_rules;
mod update_records;
mod yaml_dump;
mod yaml_load;

type Probe = fn(&[OsString]) -> i32;

/// Every probe by command word; a probe that takes no arguments ignores them.
const PROBES: [(&str, Probe); 16] = [
    (yaml_load::COMMAND, yaml_load::run),
    (yaml_dump::COMMAND, yaml_dump::run),
    (load_records::MEMORIES, load_records::run_memories),
    (load_records::NOTES, load_records::run_notes),
    (match_entries::PAIRS_BY, match_entries::run_pairs_by),
    (match_entries::DUE_COUNTS, match_entries::run_due_counts),
    (search_rank::COMMAND, search_rank::run),
    (search_memories::COMMAND, search_memories::run),
    (scan::COMMAND, scan::run),
    (session_due::COMMAND, session_due::run),
    (session_rules::COMMAND, session_rules::run),
    (session_notices::COMMAND, session_notices::run),
    (remember_text::COMMAND, remember_text::run),
    (update_records::STATE_DIR, update_records::run_state_dir),
    (update_records::HOLD, update_records::run_hold),
    (update_records::COMMAND, update_records::run),
];

/// Runs the probe `args` names and returns its exit code; `None` when the first word is not a probe.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (command, rest) = args.split_first().or_not_mine()?;
    PROBES
        .iter()
        .find(|(name, _)| command == name)
        .map(|(_, probe)| probe(rest))
        .or_not_mine()
}
