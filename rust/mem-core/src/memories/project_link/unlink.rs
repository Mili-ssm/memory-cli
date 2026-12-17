//! `mem projects unlink` (`commands/projects.py::_projects_unlink`, `_drop`, `_link_to_leave`): copy the store
//! folder of the project's link back into its `.memory/`, mark the link unlinked and clear the registry's flag; with
//! `--drop SLUG`, delete the store folder of a link already marked unlinked.
//!
//! Native for the plain shapes, in Python's order of writes: the `.memory/` line of `.git/info/exclude`, the files
//! one by one under the write lock, the `unlinked` date of the folder's `mem-project.yaml`, then the registry's
//! `link`. Everything else is [`Outcome::Defer`] before the first write: a project the registry flags but the
//! repository no longer fits (Python removes the flag and says so), a settings file with more than the link, a
//! symlink anywhere in either folder, a capture or curation run, and every refusal of Python's except the two
//! that name the link (`not linked`, `not marked unlinked`).

use super::mover::{self, Report};
use super::settings;
use super::store::{self, Link};
use super::{
    NOT_IN_A_PROJECT, PROJECT_FILE, refuse, report_lines, run_is_busy, tree_of, writable_store,
};
use crate::config::{Env, data_dir};
use crate::files::{self, os_message};
use crate::memories::PROJECT_DIR;
use crate::memories::command::exclude::{self, Exclude};
use crate::memories::command::{Outcome, defer_unported, done};
use crate::memories::locations::{Locations, git_remotes, register};
use crate::platform::safe_io::replace_file;
use crate::platform::sandbox;
use crate::platform::write_lock::{self, LockError};
use crate::yaml::{Layout, Value, dump};
use std::path::{Path, PathBuf};

/// `project_file.MAX_BYTES`: a settings file is never written larger.
const SETTINGS_LIMIT: usize = 4 * 1024;

/// What `mem projects unlink` was asked.
pub struct Request<'a> {
    pub env: &'a Env,
    /// `--root`, spelled before `projects`.
    pub root: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    /// `--drop SLUG`.
    pub drop: Option<&'a str>,
    pub today: &'a str,
}

/// Everything decided before the first write.
struct Plan {
    project: PathBuf,
    local: PathBuf,
    link: Link,
    files: Vec<mover::Rel>,
    /// The settings file to write: `None` when the link was unlinked already.
    text: Option<String>,
    exclude: Exclude,
}

/// `shares_remote`: one of the repository's remotes is the link's, or neither has a remote.
fn shares_remote(link: &Link, remotes: &[String]) -> bool {
    if remotes.is_empty() && link.remotes.is_empty() {
        return true;
    }
    remotes.iter().any(|r| link.remotes.contains(r))
}

/// `_store_for_projects`, `_runs_idle` and `_store_links` after the project: the links; `Err` is a refusal or a
/// deferral.
fn idle_links(env: &Env, store: &Path) -> Result<Vec<Link>, Outcome> {
    let Some(data) = data_dir(env) else {
        return defer_unported("no data folder");
    };
    if run_is_busy(&data, store) {
        return Err(refuse(
            "a capture or curation run is running for this store; try again when it ends.",
        ));
    }
    match store::read_links(store) {
        Some(links) => Ok(links),
        None => defer_unported("store projects Python cannot read"),
    }
}

/// `_drop`: delete the folder of a link marked unlinked.
fn drop_link(env: &Env, root: Option<&str>, slug: &str) -> Outcome {
    let links = match writable_store(root, env).and_then(|store| idle_links(env, &store)) {
        Ok(links) => links,
        Err(outcome) => return outcome,
    };
    let Some(link) = links.iter().find(|link| link.slug == slug) else {
        return refuse(&format!("the store holds no linked project {slug}."));
    };
    if !link.unlinked {
        return refuse(&format!(
            "{} is not marked unlinked; run mem projects unlink in its project first.",
            link.slug
        ));
    }
    // `shutil.rmtree` refuses a symlink with a message of its own.
    if std::fs::symlink_metadata(&link.folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Outcome::unported("a store folder that is a symlink");
    }
    match std::fs::remove_dir_all(&link.folder) {
        Ok(()) => done(format!("dropped {}\n", link.slug), String::new(), 0),
        Err(error) => refuse(&os_message(&error)),
    }
}

/// `_link_to_leave`: the link of the project; `Ok(None)` is Python's `this project is not linked.`.
fn link_to_leave(
    env: &Env,
    project: &Path,
    links: &[Link],
    remotes: &[String],
) -> Result<Option<Link>, Outcome> {
    if let Some(slug) = register::flagged_slug(env, project) {
        let Some(found) = links.iter().find(|link| link.slug == slug) else {
            return Err(refuse(&format!(
                "this project is linked to {slug} but the store holds no folder for it."
            )));
        };
        if !shares_remote(found, remotes) {
            return defer_unported("a flag the repository no longer fits: Python removes it");
        }
        return Ok(Some(found.clone()));
    }
    let live: Vec<Link> = links.iter().filter(|l| !l.unlinked).cloned().collect();
    Ok(store::named_by_remotes(&live, remotes)
        .or_else(|| store::named_by_remotes(links, remotes))
        .cloned())
}

/// `refuse_unsafe(folder)`: the files of a folder that is no symlink and holds none. A missing folder holds none;
/// a path that is no folder is left to Python.
fn safe_files(folder: &Path) -> Result<Vec<mover::Rel>, Outcome> {
    let Ok(meta) = std::fs::symlink_metadata(folder) else {
        return Ok(Vec::new());
    };
    if meta.file_type().is_symlink() {
        return Err(refuse(&format!("{} is a symlink", folder.display())));
    }
    if !folder.is_dir() {
        return defer_unported("a project folder this port does not copy into");
    }
    Ok(tree_of(folder)?.0)
}

fn decide(req: &Request<'_>) -> Result<Plan, Outcome> {
    let env = req.env;
    let Some(cwd) = req.cwd else {
        return defer_unported("no working folder");
    };
    let store = writable_store(req.root, env)?;
    let Ok(locations) = Locations::new(env, sandbox::active(env)) else {
        return defer_unported("a store path this port does not resolve");
    };
    let project = match locations.project_root(cwd, None) {
        Ok(Some(project)) => project,
        Ok(None) => return Err(refuse(NOT_IN_A_PROJECT)),
        Err(_) => return defer_unported("a project this port does not resolve"),
    };
    let links = idle_links(env, &store)?;
    let remotes = match git_remotes(&project, env) {
        Ok(Some(remotes)) => remotes,
        Ok(None) => {
            return Err(refuse(
                "git could not report this repository's remotes; try again.",
            ));
        }
        Err(_) => return defer_unported("remotes git did not report"),
    };
    let Some(link) = link_to_leave(env, &project, &links, &remotes)? else {
        return Err(refuse("this project is not linked."));
    };
    let local = project.join(PROJECT_DIR);
    let meta = std::fs::symlink_metadata(&local);
    if meta.is_ok_and(|m| !m.file_type().is_symlink() && !m.is_dir()) {
        // `refuse_unsafe` lets a file through; `back` then fails to make the folder, after the lock is taken
        if cfg!(windows) {
            return defer_unported("a project folder this port does not copy into");
        }
    } else {
        safe_files(&local)?;
    }
    let files = safe_files(&link.folder)?;
    if !link.others.iter().all(settings::plain_setting) {
        return defer_unported("a store settings file this port does not write back");
    }
    let text = if link.unlinked {
        None
    } else {
        let Some(text) = store::link_text(&link, Some(req.today), &store::Settings::of(&link))
        else {
            return defer_unported("a link text this port does not write");
        };
        if text.len() > SETTINGS_LIMIT {
            return Err(refuse(&format!(
                "{} would be {} bytes with the link, over the 4 KiB limit; nothing was written.",
                link.folder.join(PROJECT_FILE).display(),
                text.len()
            )));
        }
        Some(text)
    };
    if register::plan(env, &project, req.today).is_err() {
        return defer_unported("a registry this port cannot write");
    }
    let exclude = match exclude::plan(&project)? {
        Exclude::Failed => return defer_unported("an exclude file that cannot be read"),
        planned => planned,
    };
    if write_lock::held_in_state(env, None, || ()).is_err() {
        return defer_unported("the write lock cannot be taken");
    }
    Ok(Plan {
        project,
        local,
        link,
        files,
        text,
        exclude,
    })
}

/// `back`: copy the files of the store folder into `local`, which is made first; the store keeps every file.
fn copy_back(plan: &Plan) -> std::io::Result<Report> {
    let mut report = Report::default();
    if plan.local.exists() && !plan.local.is_dir() {
        // `Path.mkdir(exist_ok=True)` on a file: the error names the path
        let error = std::io::Error::from_raw_os_error(17);
        return Err(std::io::Error::other(
            files::io_error(&plan.local, &error).message,
        ));
    }
    std::fs::create_dir_all(&plan.local)?;
    for rel in &plan.files {
        if rel.as_slice() != [PROJECT_FILE] {
            mover::place(&plan.link.folder, &plan.local, rel, &mut report)?;
        }
    }
    restore_project_file(plan, &mut report)?;
    Ok(report)
}

/// `_restore_project_file`: the store's settings (not its `link:`) become the project's `mem-project.yaml` when it
/// has none.
fn restore_project_file(plan: &Plan, report: &mut Report) -> std::io::Result<()> {
    let target = plan.local.join(PROJECT_FILE);
    if plan.link.others.is_empty() || target.exists() {
        return Ok(());
    }
    let kept = Value::Map(plan.link.others.clone());
    let text = dump(&kept, Layout::Block).map_err(std::io::Error::other)?;
    replace_file(&target, text.as_bytes(), None)?;
    report.moved += 1;
    Ok(())
}

fn carry_out(req: &Request<'_>, plan: &Plan) -> Outcome {
    let env = req.env;
    // a store folder that vanished since the plan: Python copies nothing back and words the rest itself
    if !plan.link.folder.is_dir() {
        return Outcome::unported("the store folder of the link is gone");
    }
    if let Exclude::Write(path, text) = &plan.exclude
        && !exclude::write(path, text)
    {
        return Outcome::unported("the exclude file cannot be written");
    }
    let copied = write_lock::held_in_state(env, None, || copy_back(plan));
    let report = match copied {
        Ok(Ok(report)) => report,
        Err(LockError::Busy(busy)) => {
            return done(
                String::new(),
                format!("mem: {busy}\n"),
                write_lock::BUSY_EXIT,
            );
        }
        Ok(Err(error)) | Err(LockError::Io(error)) => return refuse(&os_message(&error)),
        Err(LockError::NoStateFolder) => return refuse(write_lock::NO_STATE_FOLDER),
    };
    if let Some(text) = &plan.text
        && let Err(error) =
            replace_file(&plan.link.folder.join(PROJECT_FILE), text.as_bytes(), None)
    {
        return refuse(&os_message(&error));
    }
    register::clear_link(env, &plan.project);
    let (moved, notices) = report_lines(&report, "copied back");
    done(
        format!(
            "unlinked {}\t{}\n{moved}",
            plan.link.slug,
            plan.local.display()
        ),
        notices,
        0,
    )
}

/// Runs `mem projects unlink`. [`Outcome::Defer`] leaves everything as it was.
#[must_use]
pub fn unlink_project(req: &Request<'_>) -> Outcome {
    if let Some(slug) = req.drop {
        return drop_link(req.env, req.root, slug);
    }
    match decide(req) {
        Ok(plan) => carry_out(req, &plan),
        Err(outcome) => outcome,
    }
}
