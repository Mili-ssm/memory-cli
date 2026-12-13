//! `mem projects link` (`commands/projects.py::_projects_link`, `link_current`): move the project's `.memory/` into
//! the store and link it there by its remotes.
//!
//! Native for the plain shapes, in Python's order of writes: the store folder, the files one by one under the write
//! lock, the `link:` of the folder's `mem-project.yaml`, then the registry (the project when it is new, then its
//! `link`). Everything else is [`Outcome::Defer`] before the first write: a git store (the merge driver), tracked
//! files, files of a hand-written `mem-project.yaml` to merge or rewrite, a name that is not printable ASCII, a
//! capture or curation run, an unreadable store project, and every refusal of Python's.

mod mover;
mod store;
mod unlink;

pub use unlink::{Request as ProjectUnlinkRequest, unlink_project};

use super::command::{Outcome, defer_unported, done};
use super::lifetimes::PROJECT_FILE;
use super::locations::{Locations, git_remotes, register};
use crate::config::{Env, data_dir, resolve_store};
use crate::files::{os_message, resolve};
use crate::platform::locks;
use crate::platform::safe_io::replace_file;
use crate::platform::sandbox;
use crate::platform::write_lock::{self, LockError};
use crate::store_history::auto_state::run_lock_held;
use mover::{MAX_NAME_BYTES, Rel, Report};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use store::Link;

/// `project_file.MAX_BYTES` less the room the move leaves for the link to grow (`project_move.HEADROOM`).
const SETTINGS_LIMIT: usize = 4 * 1024 - 512;

/// What `mem projects link` was asked.
pub struct Request<'a> {
    pub env: &'a Env,
    pub cwd: Option<&'a Path>,
    pub name: Option<&'a str>,
    pub aliases: &'a [&'a str],
    pub add_remotes: &'a [&'a str],
    pub today: &'a str,
}

/// Everything decided before the first write.
struct Plan {
    project: PathBuf,
    local: PathBuf,
    files: Vec<Rel>,
    link: Link,
    text: String,
    was_linked: bool,
}

/// Printable ASCII: the text of a name or an alias this port compares and writes as Python does.
fn plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// `_runs_idle`: whether a curation or capture run holds its lock.
fn run_is_busy(data: &Path, store: &Path) -> bool {
    run_lock_held(Some(data), store) || locks::is_held(&data.join("capture").join("run.lock"))
}

/// `_prove_writable`: a temporary file can be made in the store and in `projects/`.
fn can_create_files(store: &Path) -> bool {
    [store.to_owned(), store.join("projects")]
        .iter()
        .filter(|folder| folder.is_dir())
        .all(|folder| tempfile::tempfile_in(folder).is_ok())
}

/// The folder of the project and the files it holds, `None` when Python would refuse or this port does not move
/// them: a symlink or special file, a name over the limit, a file of settings to merge.
fn local_files(local: &Path) -> Option<Vec<Rel>> {
    let Ok(meta) = std::fs::symlink_metadata(local) else {
        return Some(Vec::new());
    };
    // `refuse_unsafe`: a folder that is a symlink is never followed.
    if meta.file_type().is_symlink() || !local.is_dir() || local.join(".git").exists() {
        return None;
    }
    let (found, _) = mover::files(local)?;
    let fits = found
        .iter()
        .all(|rel| rel.iter().all(|part| part.len() <= MAX_NAME_BYTES));
    (fits && !found.iter().any(|rel| rel.as_slice() == [PROJECT_FILE])).then_some(found)
}

/// `_new_slug` and an empty link for a project the store does not know.
fn fresh_link(
    req: &Request<'_>,
    store: &Path,
    project: &Path,
    remotes: &[String],
) -> Result<Link, Outcome> {
    let Some(folder_name) = resolve(project)
        .file_name()
        .and_then(|n| n.to_str().map(str::to_owned))
    else {
        return defer_unported("a folder name that is not text");
    };
    let taken = |slug: &str| {
        store
            .join("projects")
            .join(slug)
            .join(PROJECT_FILE)
            .exists()
    };
    let slug = store::new_slug(req.name, &folder_name, remotes, &taken);
    Ok(Link {
        folder: store.join("projects").join(&slug),
        slug,
        remotes: Vec::new(),
        aliases: Vec::new(),
        name: None,
        bare: true,
        unlinked: false,
    })
}

/// The last decisions, which read what the first write needs: the store folder, the registry, the temporary files
/// of the store and the write lock.
fn writable(req: &Request<'_>, store: &Path, project: &Path, folder: &Path) -> Result<(), Outcome> {
    if let Ok(meta) = std::fs::symlink_metadata(folder) {
        // `refuse_unsafe(link.folder)`: a store folder that is a symlink is never followed.
        match mover::files(folder) {
            Some((_, false)) if !meta.file_type().is_symlink() && folder.is_dir() => {}
            _ => return defer_unported("a store folder this port does not move into"),
        }
    }
    if register::plan(req.env, project, req.today).is_err() || !can_create_files(store) {
        return defer_unported("a registry or store this port cannot write");
    }
    if write_lock::held_in_state(req.env, None, || ()).is_err() {
        return defer_unported("the write lock cannot be taken");
    }
    Ok(())
}

fn decide(req: &Request<'_>) -> Result<Plan, Outcome> {
    let env = req.env;
    let Some(cwd) = req.cwd else {
        return defer_unported("no working folder");
    };
    if env.get("MEM_SANDBOX") == Some("1") {
        return defer_unported("a sandboxed session");
    }
    let (Some(data), Ok(store)) = (data_dir(env), resolve_store(None, env)) else {
        return defer_unported("no data folder or an unreadable store path");
    };
    let Some(store) = store else {
        return Err(refuse(NO_STORE));
    };
    if !crate::config::is_store(&store) || store.join(".git").exists() {
        return defer_unported("a store Python refuses or merges by git");
    }
    let Ok(locations) = Locations::new(env, sandbox::active(env)) else {
        return defer_unported("a store path this port does not resolve");
    };
    let Ok(Some(project)) = locations.project_root(cwd, None) else {
        return defer_unported("no project");
    };
    if run_is_busy(&data, &store) {
        return defer_unported("a run holds the store");
    }
    let local = project.join(super::PROJECT_DIR);
    let Some(files) = local_files(&local) else {
        return defer_unported("a project folder this port does not move");
    };
    let Ok(current) = locations.linked(&project) else {
        return defer_unported("a link Python resolves by writing");
    };
    // `_tracked_guard`: whenever `.memory` exists, even empty (the index may still list deleted files).
    if std::fs::symlink_metadata(&local).is_ok() {
        match crate::memories::locations::tracked_listing(&project) {
            Some(listing) if listing.is_empty() => {}
            _ => return defer_unported("files the repository may track"),
        }
    }
    let Ok(Some(remotes)) = git_remotes(&project, req.env) else {
        return defer_unported("remotes git did not report");
    };
    let Some(links) = store::read_links(&store) else {
        return defer_unported("store projects Python cannot read");
    };
    let aliases: Vec<String> = req.aliases.iter().map(|a| (*a).to_owned()).collect();
    let Some(extra) = store::normalized(req.add_remotes) else {
        return defer_unported("a remote that is not a git URL");
    };
    if !req.name.iter().chain(req.aliases).all(|text| plain(text)) {
        return defer_unported("a name that is not printable ASCII");
    }
    let base = match &current {
        Some(found) => match links.iter().find(|link| link.slug == found.slug) {
            Some(link) => Some(link),
            None => return defer_unported("a link the store does not list"),
        },
        None => store::named_by_remotes(&links, &remotes),
    };
    let link = match base {
        Some(base) => base.clone(),
        None => fresh_link(req, &store, &project, &remotes)?,
    };
    if !link.bare {
        return defer_unported("a settings file with more than the link");
    }
    let all_remotes: Vec<String> = remotes.iter().chain(&extra).cloned().collect();
    let link = Link {
        remotes: store::joined(&link.remotes, &all_remotes, false),
        aliases: store::joined(&link.aliases, &aliases, true),
        name: req.name.map(str::to_owned).or(link.name),
        ..link
    };
    let Some(text) = store::link_text(&link, None).filter(|t| t.len() <= SETTINGS_LIMIT) else {
        return defer_unported("a link too large for its settings file");
    };
    writable(req, &store, &project, &link.folder)?;
    Ok(Plan {
        project,
        local,
        files,
        was_linked: current.is_some(),
        link,
        text,
    })
}

/// `_store_for_projects` without any store named.
const NO_STORE: &str = "no store is set; run mem init.";

fn refuse(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// `_print_move` and `_move_notices` for the shapes this port moves.
fn report_lines(report: &Report, verb: &str) -> (String, String) {
    let mut out = format!(
        "{verb} {}, identical {}, renamed {}, left behind {}\n",
        report.moved,
        report.skipped,
        report.renamed.len(),
        report.left.len() + report.ignored.len()
    );
    for (before, after) in &report.renamed {
        let _ = writeln!(out, "renamed\t{before}\t{after}");
    }
    let mut err = String::new();
    for (rel, why) in &report.left {
        let _ = writeln!(
            err,
            "mem: left behind: {rel} {why}; yours stays in .memory/."
        );
    }
    for rel in &report.ignored {
        let _ = writeln!(
            err,
            "mem: left behind: {rel} is not a file a project folder holds; yours stays in .memory/."
        );
    }
    (out, err)
}

fn carry_out(req: &Request<'_>, plan: &Plan) -> Outcome {
    let env = req.env;
    let folder = &plan.link.folder;
    if let Err(error) = std::fs::create_dir_all(folder) {
        return refuse(&os_message(&error));
    }
    let moved = write_lock::held_in_state(env, None, || {
        if plan.local.is_dir() {
            mover::into_store(&plan.local, folder, &plan.files)
        } else {
            Ok(Report::default())
        }
    });
    let report = match moved {
        Ok(Ok(report)) => report,
        Ok(Err(stopped)) => {
            return refuse(&format!(
                "could not move {} into the store ({}); run mem projects link again to finish the move.",
                stopped.rel,
                os_message(&stopped.error)
            ));
        }
        Err(LockError::Busy(busy)) => {
            return done(
                String::new(),
                format!("mem: {busy}\n"),
                write_lock::BUSY_EXIT,
            );
        }
        Err(LockError::Io(error)) => return refuse(&os_message(&error)),
        Err(LockError::NoStateFolder) => return refuse(write_lock::NO_STATE_FOLDER),
    };
    // The claim comes last: a failed move leaves the project unlinked, and a second run finishes it.
    if let Err(error) = replace_file(&folder.join(PROJECT_FILE), plan.text.as_bytes(), None) {
        return refuse(&os_message(&error));
    }
    register::set_link(env, &plan.project, req.today, &plan.link.slug);
    if register::flagged_slug(env, &plan.project).as_deref() != Some(plan.link.slug.as_str()) {
        return refuse(
            "this machine's registry of projects cannot be written, so the link is not kept.",
        );
    }
    let (moved_lines, notices) = report_lines(&report, "moved");
    let verb = if plan.was_linked { "updated" } else { "linked" };
    done(
        format!(
            "{verb} {}\t{}\n{moved_lines}",
            plan.link.slug,
            folder.display()
        ),
        notices,
        0,
    )
}

/// Runs `mem projects link` for the current project. [`Outcome::Defer`] leaves everything as it was.
#[must_use]
pub fn link_project(req: &Request<'_>) -> Outcome {
    match decide(req) {
        Ok(plan) => carry_out(req, &plan),
        Err(outcome) => outcome,
    }
}
