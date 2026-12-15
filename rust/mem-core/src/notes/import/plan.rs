//! What an import does with each listed file (`sources._import_plan`, `_import_verdict`, `_flag_import`): copy it,
//! find it identical, find it in conflict, or skip it; and which text files look like a secret or a forbidden term.

use super::list::{Options, listed, note_kind};
use super::topics::Union;
use crate::config::{self, Env};
use crate::memories::scan::{ListError, read_terms, secret_in, term_hits};
use crate::memories::{Outcome, defer_unported};
use crate::platform::safe_io::refuse_symlink_chain;
use std::path::{Path, PathBuf};

/// What an import does: the files it lists, those it copies, finds identical, finds in conflict and skips, the notes
/// by kind (literature, knowledge, research) and the topics.
pub(super) struct Plan {
    pub src: PathBuf,
    pub dest: PathBuf,
    pub files: Vec<String>,
    pub todo: Vec<String>,
    pub same: Vec<String>,
    pub conflicts: Vec<String>,
    pub skipped: Vec<String>,
    pub kinds: [usize; 3],
    pub topics: Union,
}

enum Verdict {
    Skipped,
    Same,
    Conflict,
    Copy,
}

/// A file or folder on the way to `target` that is there and would make the copy fail (not a folder, or the target
/// itself not a file): Python raises after its journal, so the call is handed over before.
fn blocked(dest: &Path, target: &Path) -> bool {
    let mut here = dest.to_path_buf();
    let below = target.strip_prefix(dest).unwrap_or(target);
    let parts: Vec<_> = below.components().collect();
    for (i, part) in parts.iter().enumerate() {
        here.push(part);
        let Ok(meta) = std::fs::symlink_metadata(&here) else {
            return false;
        };
        let last = i + 1 == parts.len();
        if (last && !meta.is_file()) || (!last && !meta.is_dir()) {
            return true;
        }
    }
    false
}

fn verdict(src: &Path, dest: &Path, rel: &str, overwrite: bool) -> Result<Verdict, Outcome> {
    let target = dest.join(rel);
    if refuse_symlink_chain(dest, &target).is_err() {
        return Ok(Verdict::Skipped);
    }
    if blocked(dest, &target) {
        return defer_unported("a store path a copy cannot go through");
    }
    let Ok(data) = std::fs::read(src.join(rel)) else {
        return defer_unported("a source file that cannot be read");
    };
    if target.is_file() {
        let Ok(held) = std::fs::read(&target) else {
            return defer_unported("a store file that cannot be read");
        };
        if held == data {
            return Ok(Verdict::Same);
        }
        if !overwrite {
            return Ok(Verdict::Conflict);
        }
    }
    Ok(Verdict::Copy)
}

/// Lists the source and sorts its files by what an import does with them.
///
/// # Errors
/// A hand-over: a source or store shape this port does not judge.
pub(super) fn plan(
    (src, dest): (&Path, &Path),
    options: (&Options, bool),
    topics: Union,
) -> Result<Plan, Outcome> {
    let mut skipped = Vec::new();
    if crate::files::is_link(&src.join("topics.yaml")) {
        skipped.push("topics.yaml".to_owned());
    }
    let files = match listed(src, options.0, &mut skipped) {
        Ok(files) => files,
        Err(why) => return defer_unported(why),
    };
    let (mut todo, mut same, mut conflicts) = (Vec::new(), Vec::new(), Vec::new());
    for rel in &files {
        match verdict(src, dest, rel, options.1)? {
            Verdict::Skipped => skipped.push(rel.clone()),
            Verdict::Same => same.push(rel.clone()),
            Verdict::Conflict => conflicts.push(rel.clone()),
            Verdict::Copy => todo.push(rel.clone()),
        }
    }
    let count = |kind| {
        files
            .iter()
            .filter(|rel| note_kind(rel) == Some(kind))
            .count()
    };
    Ok(Plan {
        src: src.to_path_buf(),
        dest: dest.to_path_buf(),
        kinds: [count("literature"), count("knowledge"), count("research")],
        files,
        todo,
        same,
        conflicts,
        skipped,
        topics,
    })
}

/// `_import_text`: the text of an imported file; `None` when it cannot be read or is binary (a NUL byte). A
/// BOM-marked UTF-16 file holds NULs but is text; undecodable bytes are dropped (`errors="ignore"`).
fn text_of(path: &Path) -> Option<String> {
    let raw = std::fs::read(path).ok()?;
    let bom = raw
        .get(..2)
        .filter(|b| matches!(b, [0xff, 0xfe] | [0xfe, 0xff]));
    if let Some(bom) = bom {
        let big = bom == [0xfe, 0xff];
        let units = raw[2..].as_chunks::<2>().0.iter().map(|pair| {
            if big {
                u16::from_be_bytes(*pair)
            } else {
                u16::from_le_bytes(*pair)
            }
        });
        return Some(char::decode_utf16(units).filter_map(Result::ok).collect());
    }
    if raw.contains(&0) {
        return None;
    }
    Some(
        raw.utf8_chunks()
            .map(|chunk| chunk.valid())
            .collect::<String>(),
    )
}

/// `_flag_import`: the imported text files whose text matches a secret pattern or a hard term.
///
/// # Errors
/// A hand-over: a text whose Unicode tables may differ for the forbidden terms.
pub(super) fn flagged(src: &Path, files: &[String], env: &Env) -> Result<Vec<String>, Outcome> {
    let listed = config::config_dir(env).map(|base| base.join("forbidden-terms"));
    let terms = match listed.as_deref().map(read_terms) {
        None | Some(Err(ListError::Unreadable)) => Vec::new(),
        Some(Ok(terms)) => terms.into_iter().filter(|term| !term.soft).collect(),
        Some(Err(ListError::Uncertain(why))) => return defer_unported(why.0),
    };
    let mut found = Vec::new();
    for rel in files {
        let Some(text) = text_of(&src.join(rel)) else {
            continue;
        };
        let hit = secret_in(&[text.as_str()]).is_some() || {
            let Ok(hits) = term_hits(&[text.as_str()], &terms, None) else {
                return defer_unported(
                    "a text whose Unicode tables may differ for the forbidden terms",
                );
            };
            !terms.is_empty() && !hits.is_empty()
        };
        if hit {
            found.push(rel.clone());
        }
    }
    Ok(found)
}
