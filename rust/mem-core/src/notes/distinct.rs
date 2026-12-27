//! `mem distinct NOTE NOTE` (`commands/memory/pairs.py::_distinct_notes`, `_distinct_write`): each note lists the
//! other's handle in `distinct_from`, so curation stops pairing them. The two writes and their one `.curation-log`
//! group are undone together by `mem restore`.

use super::discover::read_note;
use super::note_edit::{CURATION_LOG, refusal};
use super::resolve::{Resolved, handle, resolve_note};
use crate::config::Env;
use crate::files;
use crate::frontmatter;
use crate::memories::{Outcome, done, group_line, run_locked, writable_store};
use crate::platform::file_journal::sha256_hex;
use crate::platform::safe_io;
use crate::platform::store_write::Written;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// One of the two notes: its file and its path below the root.
type Named = (PathBuf, String);

fn named(root: &Path, arg: &str) -> Option<Named> {
    match (!arg.starts_with("m:")).then(|| resolve_note(root, arg, true))? {
        Resolved::One(path, rel) => Some((path, rel)),
        _ => None,
    }
}

/// A note as it is (its bytes, for the undo) and as it will be, with `other` in its `distinct_from`.
struct Edit {
    path: PathBuf,
    rel: String,
    before: Vec<u8>,
    original: String,
    after: String,
}

fn edit(root: &Path, (path, rel): &Named, other: &str) -> Result<Edit, Outcome> {
    let refused = |why: &str| refusal(&format!("{rel}: {why}; nothing was written"));
    if safe_io::refuse_symlink_chain(root, path).is_err() {
        return Err(refused("it is a link or behind one"));
    }
    let note = read_note("knowledge", path, rel.clone());
    if let Some(error) = &note.error {
        return Err(refused(error));
    }
    let Value::Map(_) = note.meta else {
        return Err(refused("the frontmatter is not a set of fields"));
    };
    let before = std::fs::read(path).map_err(|e| refused(&files::io_error(path, &e).message))?;
    let Ok(original) = String::from_utf8(before.clone()) else {
        return Err(refused(files::body::NOT_UTF8));
    };
    let mut known: Vec<String> = match super::meta::get(&note.meta, "distinct_from") {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Str(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    known.push(other.to_owned());
    known.sort();
    known.dedup();
    let list = Value::List(known.into_iter().map(Value::Str).collect());
    let after = frontmatter::set_field(&note.text, "distinct_from", Some(&list))
        .map_err(|_| refused("`distinct_from` cannot be written"))?;
    Ok(Edit {
        path: path.clone(),
        rel: rel.clone(),
        before,
        original,
        after,
    })
}

/// The two notes, then the log group.
fn write(root: &Path, edits: &[Edit; 2], group: &str, written: &mut Written) -> Result<(), String> {
    let failed = |path: &Path, e: &std::io::Error| files::io_error(path, e).message;
    for edit in edits {
        safe_io::replace_file(&edit.path, edit.after.as_bytes(), None)
            .map_err(|e| failed(&edit.path, &e))?;
        written.file(&edit.path, Some(edit.before.clone()));
    }
    let now = usage::utc_now();
    let lines: String = edits
        .iter()
        .map(|edit| {
            group_line(
                &now,
                "distinct",
                (&edit.rel, group),
                (&edit.original, &sha256_hex(edit.after.as_bytes())),
            )
        })
        .collect();
    let log = root.join(CURATION_LOG);
    written.append(&log, &lines).map_err(|e| failed(&log, &e))
}

/// What the call asks.
pub struct DistinctRequest<'a> {
    pub env: &'a Env,
    pub store: &'a Path,
    /// The working folder, for the usage line.
    pub cwd: Option<&'a Path>,
    pub names: (&'a str, &'a str),
    /// The id of the log group.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

fn apply(call: &DistinctRequest, pair: (&Named, &Named)) -> Result<Outcome, Outcome> {
    let store = writable_store(Some(call.store))?;
    let root = files::real_path(store).map_err(|_| refusal("the store cannot be resolved"))?;
    let (first, second) = pair;
    if first.0 == second.0 {
        return Err(refusal("distinct needs two different notes."));
    }
    let names = (handle(&first.1), handle(&second.1));
    let edits = [edit(&root, first, names.1)?, edit(&root, second, names.0)?];
    let Some(group) = (call.new_group)() else {
        return Err(refusal(
            "no random id for the log group; nothing was written",
        ));
    };
    let mut written = Written::default();
    write(&root, &edits, &group, &mut written)
        .map_err(|why| refusal(&written.report(&why, "; nothing was written")))?;
    usage::log_usage(
        Some(&root),
        &[
            ("cmd", Json::Str("distinct".to_owned())),
            ("scope", Json::Str("note".to_owned())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    Ok(done(
        format!("{}\tkept apart from {}\n", names.0, names.1),
        String::new(),
        0,
    ))
}

/// Runs `mem distinct` for two notes of the store; `None` when the two arguments do not each name one note, so
/// they may be memories.
#[must_use]
pub fn distinct_notes(call: &DistinctRequest) -> Option<Outcome> {
    let first = named(call.store, call.names.0)?;
    let second = named(call.store, call.names.1)?;
    Some(run_locked(call.env, || apply(call, (&first, &second))))
}
