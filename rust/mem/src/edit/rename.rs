//! Mirrors `memory_cli/commands/edit.py` (`cmd_rename`).
//!
//! `mem [--root ROOT] rename NOTE NEW_STEM`: the two words and nothing else, each text that does not start with a
//! dash. `--help` and `-h`, an option, a `=` form, a missing or a third word, and every refusal of Python's that
//! this port does not word go to `mem-py` unchanged (`mem_core::notes::rename_note`): the decision is made before
//! the first write. Help is Python's on every system.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::notes::{RenameRequest, rename_note};
use std::ffi::OsString;

/// The two words of `rename NOTE NEW_STEM`; `None` for any other shape.
fn words(rest: &[OsString]) -> Option<(&str, &str)> {
    let [note, stem] = rest else {
        return None;
    };
    let (note, stem) = (note.to_str()?, stem.to_str()?);
    (!note.starts_with('-') && !stem.starts_with('-')).then_some((note, stem))
}

/// Runs `mem rename` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["rename"]).or_not_mine()?;
    let (note, new_stem) = words(rest).or_unparsed(&["rename"], rest)?;
    let env = Env::from_process();
    let root = match cli::writable_store_folder(root_arg, &env, "rename") {
        Ok(root) => root,
        Err(done) => return done,
    };
    let request = RenameRequest {
        store: Some(&root),
        note,
        new_stem,
        new_group: &cli::new_group,
    };
    cli::answer(rename_note(&request))
}

#[cfg(test)]
mod tests {
    use super::words;
    use std::ffi::OsString;

    fn given(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_note_and_the_new_stem_are_native() {
        assert_eq!(words(&given(&["a", "b"])), Some(("a", "b")));
        assert_eq!(words(&given(&["", "b"])), Some(("", "b")));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            given(&[]),
            given(&["a"]),
            given(&["a", "b", "c"]),
            given(&["-h"]),
            given(&["--help"]),
            given(&["-a", "b"]),
            given(&["a", "-b"]),
            given(&["a", "--"]),
        ] {
            assert!(words(&other).is_none(), "{other:?}");
        }
    }
}
