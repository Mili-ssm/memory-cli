//! `mem __load-memories [--scope project|global] DIR...` and `mem __load-notes ROOT`: hidden, test-only entries for
//! the differential tests (`tests/parity/test_load_records.py`). Each prints the canonical JSON of what `mem-core`
//! loads (`memories::to_json`, `notes::to_json`). Not in `--help`, not a supported command.

use mem_core::memories::{self, Scope};
use mem_core::notes;
use std::ffi::OsString;
use std::path::PathBuf;

/// The command word that selects the memories entry.
pub(super) const MEMORIES: &str = "__load-memories";
/// The command word that selects the notes entry.
pub(super) const NOTES: &str = "__load-notes";

/// The scope and folders of `__load-memories`; the scope defaults to `global`.
fn memory_args(args: &[OsString]) -> Option<(Scope, Vec<PathBuf>)> {
    let (scope, folders) = match args {
        [flag, name, rest @ ..] if flag == "--scope" => {
            let scope = match name.to_str()? {
                "project" => Scope::Project,
                "global" => Scope::Global,
                _ => return None,
            };
            (scope, rest)
        }
        _ => (Scope::Global, args),
    };
    (!folders.is_empty()).then(|| (scope, folders.iter().map(PathBuf::from).collect()))
}

/// Runs `__load-memories` with the arguments after the command word and returns the exit code.
pub(super) fn run_memories(args: &[OsString]) -> i32 {
    let Some((scope, folders)) = memory_args(args) else {
        eprintln!("usage: mem __load-memories [--scope project|global] DIR...");
        return 2;
    };
    let loaded: Vec<_> = folders
        .iter()
        .flat_map(|folder| memories::load_memories(folder, scope))
        .collect();
    println!("{}", memories::to_json(&loaded));
    0
}

/// Runs `__load-notes` with the arguments after the command word and returns the exit code.
pub(super) fn run_notes(args: &[OsString]) -> i32 {
    let [root] = args else {
        eprintln!("usage: mem __load-notes ROOT");
        return 2;
    };
    println!(
        "{}",
        notes::to_json(&notes::discover_notes(&PathBuf::from(root)))
    );
    0
}

#[cfg(test)]
mod tests {
    use super::memory_args;
    use mem_core::memories::Scope;
    use std::ffi::OsString;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn scope_is_optional_and_a_folder_is_required() {
        let (scope, folders) = memory_args(&args(&["a", "b"])).expect("folders");
        assert_eq!((scope, folders.len()), (Scope::Global, 2));
        let (scope, _) = memory_args(&args(&["--scope", "project", "a"])).expect("scope");
        assert_eq!(scope, Scope::Project);
        assert!(memory_args(&args(&["--scope", "project"])).is_none());
        assert!(memory_args(&args(&["--scope", "x", "a"])).is_none());
        assert!(memory_args(&args(&[])).is_none());
    }
}
