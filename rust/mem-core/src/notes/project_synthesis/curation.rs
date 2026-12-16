//! The project synthesis blocks of `mem curate` (`commands/curate.py` `_curate_project_syntheses`,
//! `_stale_part_lines`): the files that do not load, then the parts that are possibly stale, one reason printed once
//! with the `p:` ids under it when several parts share it. Read-only; a shape this port does not read as Python does
//! is a deferral, answered before anything is printed.

use super::load::{self, Loaded};
use super::show::describe;
use super::tree::{self, Freshness};
use crate::config::Env;
use crate::memories::SynthesisBlock;
use std::path::Path;

/// `_curate_project_syntheses` of the project at `root` whose memory folder is `memory`, for a session in `cwd`.
///
/// # Errors
/// The reason Python must answer: a synthesis file this port does not read exactly as Python does.
pub fn curation_block(
    env: &Env,
    cwd: &Path,
    root: &Path,
    memory: &Path,
) -> Result<SynthesisBlock, &'static str> {
    let loaded = load::load_each(memory)?;
    let top = tree::worktree(cwd, root, env);
    Ok(SynthesisBlock {
        none: loaded.found.is_empty() && loaded.broken.is_empty(),
        lines: lines(&loaded, &top),
    })
}

fn lines(loaded: &Loaded, top: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !loaded.broken.is_empty() {
        out.push("-- project syntheses: unreadable --".to_owned());
        out.extend(
            loaded
                .broken
                .iter()
                .map(|(path, error)| format!("{path}\t{error}")),
        );
    }
    out.extend(stale_lines(loaded, top));
    out
}

/// `_stale_part_lines`: reasons in the order they first appear.
fn stale_lines(loaded: &Loaded, top: &Path) -> Vec<String> {
    let mut reasons: Vec<(&'static str, Vec<String>)> = Vec::new();
    for (name, parts) in &loaded.found {
        for part in parts {
            let state = tree::freshness(top, part.commit.as_deref(), &part.paths);
            if state == Freshness::Fresh {
                continue;
            }
            let reason = describe(state);
            let id = format!("p:{name}#{}", part.handle);
            match reasons.iter_mut().find(|(known, _)| *known == reason) {
                Some((_, ids)) => ids.push(id),
                None => reasons.push((reason, vec![id])),
            }
        }
    }
    if reasons.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["-- project syntheses: possibly stale --".to_owned()];
    for (reason, ids) in reasons {
        if let [only] = ids.as_slice() {
            out.push(format!("{only}\t{reason}"));
        } else {
            out.push(reason.to_owned());
            out.extend(ids.iter().map(|id| format!("  {id}")));
        }
    }
    out
}
