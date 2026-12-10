//! The `memories:` line of `mem stats` (`_stats_memory_line`).

use super::super::command::scope;
use super::super::{Memory, Outcome, quarantined};
use crate::config::Env;
use std::path::Path;

/// What the line needs: the environment, the working folder, the store when it is a folder, and the day.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
}

/// The count of live project and global memories and of dead ones, `None` when the store holds no memory at all.
/// A record that cannot be read counts as dead, as Python counts it.
///
/// # Errors
/// [`Outcome::Defer`] for a location Python resolves with side effects or differently.
pub fn memory_line(call: &Call<'_>) -> Result<Option<String>, Outcome> {
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    if scopes.project.is_empty() && scopes.global.is_empty() {
        return Ok(None);
    }
    let live_of = |group: &[Memory]| {
        group
            .iter()
            .filter(|m| !quarantined(m) && m.is_live(call.today))
            .count()
    };
    let kept = |group: &[Memory]| group.iter().filter(|m| !quarantined(m)).count();
    let (project, global) = (live_of(&scopes.project), live_of(&scopes.global));
    let dead = kept(&scopes.project) + kept(&scopes.global) - project - global;
    Ok(Some(format!(
        "memories: {project} live project, {global} live global ({dead} dead)"
    )))
}
