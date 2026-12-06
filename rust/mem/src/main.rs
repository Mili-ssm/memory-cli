//! The `mem` command. `mem confirm` / `mem observe` of a memory handle, `mem remember` in the project scope, `mem show` of notes, `mem find`, `mem index`, `mem search` and `mem session-index` (without `--hook`) and `mem hook offload-policy` / `session-index status` are native; every other argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.
//!
//! `MEM_IMPL=python` forces the Python engine for every command, ported or not (the escape hatch, and the way the
//! parity tests compare the two). Once a command is ported, `ported` handles it before the fallback is tried.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the binary is the one crate that talks to the terminal"
)]

mod cli;
mod confirm;
mod fallback;
mod find;
mod hook;
mod index;
mod load_records;
mod match_entries;
mod remember;
mod scan;
mod search;
mod search_memories;
mod search_rank;
mod session_due;
mod session_index;
mod session_notices;
mod session_rules;
mod show;
mod update_records;
mod yaml_dump;
mod yaml_load;

/// Runs a ported command and returns its exit code; `None` when the command is not ported. The only entries are the
/// hidden test-only `__yaml-load`, `__yaml-dump`, `__load-memories`, `__load-notes`, `__pairs-by`, `__due-counts`, `__search-rank`, `__search-memories`, `__session-due`, `__session-notices`, `__session-rules`, `__scan`, `__update`, `__remember-text`, `__state-dir` and `__hold-write-lock`, `confirm` and `observe` of a handle (`confirm.rs`), `remember` for the project scope (`remember.rs`), `show` for notes (`show.rs`), `find` (`find.rs`), `index` (`index.rs`), `search` (`search.rs`), `session-index` (`session_index.rs`) and `hook` for `offload-policy` and `session-index status` (`hook.rs`), which hand back any call they do not print by themselves.
fn ported(args: &[std::ffi::OsString]) -> Option<i32> {
    match args.split_first() {
        Some((command, rest)) if command == yaml_load::COMMAND => Some(yaml_load::run(rest)),
        Some((command, rest)) if command == yaml_dump::COMMAND => Some(yaml_dump::run(rest)),
        Some((command, rest)) if command == load_records::MEMORIES => {
            Some(load_records::run_memories(rest))
        }
        Some((command, rest)) if command == load_records::NOTES => {
            Some(load_records::run_notes(rest))
        }
        Some((command, rest)) if command == match_entries::PAIRS_BY => {
            Some(match_entries::run_pairs_by(rest))
        }
        Some((command, rest)) if command == match_entries::DUE_COUNTS => {
            Some(match_entries::run_due_counts(rest))
        }
        Some((command, rest)) if command == search_rank::COMMAND => Some(search_rank::run(rest)),
        Some((command, rest)) if command == search_memories::COMMAND => {
            Some(search_memories::run(rest))
        }
        Some((command, rest)) if command == scan::COMMAND => Some(scan::run(rest)),
        Some((command, rest)) if command == session_due::COMMAND => Some(session_due::run(rest)),
        Some((command, rest)) if command == session_rules::COMMAND => {
            Some(session_rules::run(rest))
        }
        Some((command, rest)) if command == session_notices::COMMAND => {
            Some(session_notices::run(rest))
        }
        Some((command, _)) if command == remember::TEXT => Some(remember::run_text()),
        Some((command, _)) if command == update_records::STATE_DIR => {
            Some(update_records::run_state_dir())
        }
        Some((command, _)) if command == update_records::HOLD => Some(update_records::run_hold()),
        Some((command, rest)) if command == update_records::COMMAND => {
            Some(update_records::run(rest))
        }
        _ => hook::run(args)
            .or_else(|| confirm::run(args))
            .or_else(|| remember::run(args))
            .or_else(|| show::run(args))
            .or_else(|| find::run(args))
            .or_else(|| index::run(args))
            .or_else(|| search::run(args))
            .or_else(|| session_index::run(args)),
    }
}

/// Whether `MEM_IMPL` (its value, when set) forces the Python engine.
fn python_forced(impl_choice: Option<&std::ffi::OsStr>) -> bool {
    impl_choice.is_some_and(|value| value == "python")
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !python_forced(std::env::var_os("MEM_IMPL").as_deref())
        && let Some(code) = ported(&args)
    {
        std::process::exit(code);
    }
    std::process::exit(fallback::run(&args));
}

#[cfg(test)]
mod tests {
    use super::python_forced;
    use std::ffi::OsStr;

    #[test]
    fn only_the_value_python_forces_the_fallback() {
        assert!(python_forced(Some(OsStr::new("python"))));
        assert!(!python_forced(None));
        assert!(!python_forced(Some(OsStr::new("rust"))));
        assert!(!python_forced(Some(OsStr::new("python-process"))));
    }
}
