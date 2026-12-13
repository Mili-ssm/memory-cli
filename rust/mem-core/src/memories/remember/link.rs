//! The automatic link of a first write (`commands/memory/remember.py::_remember_auto_link`,
//! `locations.auto_link`, `_link_now`): when the owner's `link-remotes` file consents, a typed `mem remember` in a
//! project links it to the store first, and the memory goes to the linked folder.
//!
//! Decided before the first write ([`decide`]); carried out by [`carry_out`], which is the native `mem projects
//! link`. A call this port cannot answer the way Python does is [`Outcome::Defer`] from `decide`, before the link
//! or the memory is written. The lines a link prints (`announced` and the linker's notices) are returned to the
//! caller of `remember::run`, which prints them before anything else (see `Remembered`).

use super::{Call, Target};
use crate::config::{is_store, resolve_store};
use crate::memories::command::{Outcome, defer_unported, in_read_only_store};
use crate::memories::locations::link_candidate;
use crate::memories::{ProjectLinkRequest, link_project};
use std::path::Path;

/// What the consent of `link-remotes` settles for the call.
pub(super) enum Decision {
    /// Nothing to link: the memory goes where it was going.
    Stay,
    /// The store already has a folder named so: the notice for standard error, and the memory stays in `.memory/`.
    Notice(String),
    /// Link the project under this slug, then write in its new folder.
    Link(String),
}

/// `_remember_auto_link`'s conditions and `_link_candidate`: reads only.
pub(super) fn decide(call: &Call, target: &Target) -> Result<Decision, Outcome> {
    let Some(project) = target.project.as_deref() else {
        return Ok(Decision::Stay);
    };
    // a typed `mem remember` names no origin; a linked project already has its folder
    if call.origin.is_some()
        || call.env.get("MEM_PROJECT").is_some()
        || target.folder.parent() != Some(project)
    {
        return Ok(Decision::Stay);
    }
    let Ok(found) = link_candidate(call.env, call.sandboxed, project, call.store) else {
        return defer_unported("a link-remotes consent this port cannot read as Python does");
    };
    let (Some(slug), Some(store)) = (found, call.store) else {
        return Ok(Decision::Stay);
    };
    if store.join("projects").join(&slug).exists() {
        return Ok(Decision::Notice(format!(
            "mem: the store already has a project folder named {slug}; to link this one, run mem projects link --name <other>. Writing in .memory/.\n"
        )));
    }
    // `_store_for_projects` refuses a store with no marker: nothing is linked and the memory stays in `.memory/`
    if !is_store(store) {
        return Ok(Decision::Stay);
    }
    // the native link works on the store the environment names; `--root` may name another
    if resolve_store(None, call.env).ok().flatten().as_deref() != Some(store) {
        return defer_unported("a store named by --root that the link would not use");
    }
    // Python recomputes the target after the link and refuses a folder of a read-only store
    if in_read_only_store(call.store, &[project, &store.join("projects").join(&slug)]) {
        return defer_unported("a read-only store");
    }
    Ok(Decision::Link(slug))
}

/// `_link_now` for the native linker: `Some(notices)` once the project is linked (the linker's own notices),
/// `None` when the linker refuses (Python keeps the local `.memory/`).
///
/// # Errors
/// [`Outcome::Defer`] when the linker leaves the call to Python before it writes.
pub(super) fn carry_out(call: &Call, cwd: &Path) -> Result<Option<String>, Outcome> {
    match link_project(&ProjectLinkRequest {
        env: call.env,
        root: None,
        cwd: Some(cwd),
        name: None,
        aliases: &[],
        add_remotes: &[],
        today: call.today,
    }) {
        Outcome::Done {
            stderr, code: 0, ..
        } => Ok(Some(stderr)),
        // a refusal: `link_here` raises ValueError or OSError and Python goes on in `.memory/`
        Outcome::Done { code: 2, .. } => Ok(None),
        Outcome::Done { .. } => defer_unported("a link that stops on a busy store"),
        defer @ Outcome::Defer(_) => Err(defer),
    }
}

/// The line that announces a link.
pub(super) fn announced(slug_of_link: &str) -> String {
    format!(
        "mem: linked this project to the store as {slug_of_link} (its remote matches link-remotes); undo with mem projects unlink\n"
    )
}
