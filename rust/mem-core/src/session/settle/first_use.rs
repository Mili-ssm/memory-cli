//! The first use of the settle state (`verdicts.load_state` with no `.settle-state.json`, `save_state`,
//! `_ensure_ignored`): every stem that is not in quarantine counts as judged, and the store's `.gitignore` gets the
//! settle lines when a `.git` is there. Every settle subcommand that reads the state does it, `log` and `due`
//! included, before anything else it does.
//!
//! The decision ([`plan`]) reads the `.gitignore`, proves the folder takes a new file and writes nothing, so a caller
//! that must hand the call over still leaves the machine as it was; [`Init::write`] makes the writes in Python's
//! order (`.gitignore`, then the state), and its failures are worded as Python words them. A state write that fails
//! after that proof (a race) is the `OSError` Python prints, exit 2: no hand-over follows a write.
//!
//! `ByteExact`: a folder that takes no new file (Python names the random temporary file of `mkstemp`) is handed over
//! before any write.

use super::STATE_NAME;
use super::found::unjudged;
use super::state::{State, refusal};
use crate::files::{decode_utf8, io_error, oserror_text};
use crate::memories::{Memory, Outcome, defer_byte_exact};
use crate::platform::safe_io;
use crate::platform::store_write::SETTLE_STATE;
use crate::py::{splitlines, universal_newlines};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// `commit.SETTLE_FILES` and the merge scratch files: what `ensure_ignored` adds to a store's `.gitignore`.
const IGNORED: [&str; 4] = [".settle-log", SETTLE_STATE, ".settle-lock", ".merge_file_*"];

/// What the first use writes: the lines to append to a `.gitignore`, and the state.
#[derive(Debug, Clone)]
pub(super) struct Init {
    ignore: Option<(PathBuf, String)>,
    pub(super) state: State,
}

/// The first use over the memories of `folder`.
///
/// # Errors
/// The refusal Python prints for a `.gitignore` it cannot read, or the hand-over for a stat it raises on.
pub(super) fn plan(folder: &Path, memories: &[Memory]) -> Result<Init, Outcome> {
    let judged = unjudged(memories, &HashSet::new());
    if tempfile::tempfile_in(folder).is_err() {
        return defer_byte_exact(
            "a state write whose failure Python words with a temporary file's name",
        );
    }
    Ok(Init {
        ignore: ignore_append(folder)?,
        state: State::first_use(&judged),
    })
}

impl Init {
    /// `_ensure_ignored` then `write_json`.
    ///
    /// # Errors
    /// The refusal for an append that fails (a `.gitignore` that is a link, a folder that cannot be written), or for
    /// a state write that fails after [`plan`] proved the folder takes a file.
    pub(super) fn write(&self, folder: &Path) -> Result<(), Outcome> {
        if let Some((path, text)) = &self.ignore {
            safe_io::append_text(path, text)
                .map_err(|error| refusal(&io_error(path, &error).message))?;
        }
        replace_state(folder, &self.state.dumps(), true)
    }
}

/// `write_json` of the state text. `wrote` says an earlier write of this call is on disk.
///
/// # Errors
/// Python words a failure with the random name of its temporary file: the hand-over while nothing was written, the
/// refusal (exit 2) with the text the OS error gives once something was.
pub(super) fn replace_state(folder: &Path, text: &str, wrote: bool) -> Result<(), Outcome> {
    safe_io::replace_file(&folder.join(STATE_NAME), text.as_bytes(), Some(0o600)).or_else(|error| {
        if wrote {
            Err(refusal(&oserror_text(&error)))
        } else {
            defer_byte_exact(
                "a state write whose failure Python words with a temporary file's name",
            )
        }
    })
}

/// The `.gitignore` append of `_ensure_ignored`: the store (the memories folder or its parent) that holds a
/// `.git`, with the settle lines its `.gitignore` lacks.
fn ignore_append(folder: &Path) -> Result<Option<(PathBuf, String)>, Outcome> {
    let parent = folder.parent().map(Path::to_path_buf);
    let Some(store) = std::iter::once(folder.to_path_buf())
        .chain(parent)
        .find(|candidate| candidate.join(".git").exists())
    else {
        return Ok(None);
    };
    let path = store.join(".gitignore");
    let text = match std::fs::metadata(&path) {
        Ok(_) => {
            let bytes =
                std::fs::read(&path).map_err(|error| refusal(&io_error(&path, &error).message))?;
            let text = decode_utf8(bytes).map_err(|error| refusal(&error.message))?;
            universal_newlines(&text)
        }
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            String::new()
        }
        Err(_) => return defer_byte_exact("a stat Python raises on"),
    };
    let have = splitlines(&text);
    let missing: Vec<&str> = IGNORED
        .into_iter()
        .filter(|line| !have.contains(line))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    let prefix = if !have.is_empty() && !text.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let lines = missing.join("\n");
    Ok(Some((path, format!("{prefix}{lines}\n"))))
}

#[cfg(test)]
mod tests {
    use super::ignore_append;

    #[test]
    fn the_gitignore_gets_the_settle_lines_python_adds() {
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("memories");
        std::fs::create_dir(&folder).expect("memories");
        assert_eq!(ignore_append(&folder), Ok(None));
        std::fs::create_dir(dir.path().join(".git")).expect(".git");
        let (path, add) = ignore_append(&folder).expect("ok").expect("an append");
        assert_eq!(path, dir.path().join(".gitignore"));
        assert_eq!(
            add,
            ".settle-log\n.settle-state.json\n.settle-lock\n.merge_file_*\n"
        );
        std::fs::write(&path, "x\n.settle-lock").expect("write");
        let (_, add) = ignore_append(&folder).expect("ok").expect("an append");
        assert_eq!(add, "\n.settle-log\n.settle-state.json\n.merge_file_*\n");
        std::fs::write(
            &path,
            ".settle-log\n.settle-state.json\n.settle-lock\n.merge_file_*\n",
        )
        .expect("write");
        assert_eq!(ignore_append(&folder), Ok(None));
    }
}
