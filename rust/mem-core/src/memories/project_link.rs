//! `mem projects link` (`commands/projects.py::_projects_link`, `link_current`): move the project's `.memory/` into
//! the store and link it there by its remotes.
//!
//! Native for the plain shapes, in Python's order of writes: the store folder, the files one by one under the write
//! lock, the `link:` of the folder's `mem-project.yaml`, then the registry (the project when it is new, then its
//! `link`). A link Python resolves by remote is recorded in the registry first (the project when it is new, then its
//! `link`), before any refusal that follows; a flag naming a store folder that is missing is Python's own refusal.
//! A git store whose clone does not route `projects/*/*.md` to the merge driver gets it registered first, as
//! Python does. Everything else is [`Outcome::Defer`] before the first write: tracked
//! files, a `mem-project.yaml` of the project whose settings are more than whole-number `lifetimes` (text this port
//! cannot parse, any other value), a store file with more than the link, a name that is not printable ASCII, an
//! unreadable store project, and every other refusal of Python's. The project's `mem-project.yaml` is merged as
//! `settings` says: its `lifetimes` join the store's file, any other key is dropped with a notice, and a file too
//! large, not UTF-8 or not a mapping is left behind (one that cannot be read at all goes to Python). A capture or
//! curation run of the store is refused in Python's words.

mod mover;
mod settings;
mod store;
mod unlink;

pub(in crate::memories) use store::stored_folder;
pub use unlink::{Request as ProjectUnlinkRequest, unlink_project};

use super::command::{Outcome, defer_unported, done, refuse_unreachable};
use super::lifetimes::PROJECT_FILE;
use super::locations::{Locations, Refusal, git_remotes, register};
use crate::config::{self, Env, data_dir, resolve_store};
use crate::files::{os_message, resolve};
use crate::platform::locks;
use crate::platform::safe_io::replace_file;
use crate::platform::sandbox;
use crate::platform::write_lock::{self, LockError};
use crate::store_history::auto_state::run_lock_held;
use crate::store_history::sync::{self, Routing};
use mover::{MAX_NAME_BYTES, Rel, Report, Unsafe};
use settings::Local;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use store::{Link, Settings};

/// `project_file.MAX_BYTES` less the room the move leaves for the link to grow (`project_move.HEADROOM`).
const SETTINGS_LIMIT: usize = 4 * 1024 - 512;

/// What `mem projects link` was asked.
pub struct Request<'a> {
    pub env: &'a Env,
    /// `--root`, spelled before `projects`.
    pub root: Option<&'a str>,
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
    /// What the project's own `mem-project.yaml` brings.
    project_file: Local,
}

/// Printable ASCII: the text of a name or an alias this port compares and writes as Python does.
fn plain(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// `_runs_idle`: whether a curation or capture run holds its lock.
pub(super) fn run_is_busy(data: &Path, store: &Path) -> bool {
    run_lock_held(Some(data), store) || locks::is_held(&data.join("capture").join("run.lock"))
}

/// A hand-over that leaves the machine as it was.
fn deferral(why: &'static str) -> Outcome {
    defer_unported::<()>(why).unwrap_err()
}

/// The files of the project's folder, as `refuse_unsafe(local)` and `_files` see them. A symlink or special file
/// is Python's refusal; [`Outcome::Defer`] for a folder this port does not move (a file where a folder is).
fn local_files(local: &Path) -> Result<(Vec<Rel>, bool), Outcome> {
    let Ok(meta) = std::fs::symlink_metadata(local) else {
        return Ok((Vec::new(), false));
    };
    if meta.file_type().is_symlink() {
        return Err(refuse(&format!("{} is a symlink", local.display())));
    }
    if !local.is_dir() {
        return Err(deferral("a project folder this port does not move"));
    }
    tree_of(local)
}

/// [`mover::tree`] as an outcome: Python's refusal, or a deferral for what this port does not read.
pub(super) fn tree_of(folder: &Path) -> Result<(Vec<Rel>, bool), Outcome> {
    mover::tree(folder).map_err(|unsafe_| match unsafe_ {
        Unsafe::Refuse(line) => refuse(&line),
        Unsafe::Defer => deferral("a project folder this port does not move"),
    })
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
        others: Vec::new(),
        place: usize::MAX,
        unlinked: false,
    })
}

/// `_store_for_projects` after the sandbox: the writable store of the call, or Python's refusal.
pub(super) fn writable_store(root: Option<&str>, env: &Env) -> Result<PathBuf, Outcome> {
    let Ok(store) = resolve_store(root, env) else {
        return defer_unported("a store path this port does not resolve");
    };
    let Some(store) = store else {
        return Err(refuse(NO_STORE));
    };
    // Python's `Path(root)` writes the separators as `\` on Windows (`../other` prints `..\other`)
    #[cfg(windows)]
    let store: PathBuf = store.components().collect();
    if !store.is_dir() {
        return Err(refuse("the store does not exist; run mem init."));
    }
    if !crate::config::is_store(&store) {
        return Err(refuse(
            "the store is not writable: it has no mem-store.yaml.",
        ));
    }
    // `_prove_writable`: a temporary file can be made in the store and in `projects/`.
    for folder in [store.clone(), store.join("projects")] {
        if folder.is_dir()
            && let Err(error) = tempfile::tempfile_in(&folder)
        {
            return Err(refuse(&format!(
                "the store is not writable: {}.",
                os_message(&error)
            )));
        }
    }
    Ok(store)
}

/// `_tracked_guard`: whenever `.memory` exists, even empty (the index may still list deleted files), unless the
/// project is linked and its memories are not in the repository.
fn tracked_guard(project: &Path, local: &Path) -> Result<(), Outcome> {
    if std::fs::symlink_metadata(local).is_err() {
        return Ok(());
    }
    let unknown = ".memory/ holds files the repository may track, or git could not say whether it does \
                   (tracked files are not moved); nothing was moved.";
    if local.join(".git").exists() {
        return Err(refuse(unknown));
    }
    match crate::memories::locations::tracked_listing(project) {
        None => Err(refuse(unknown)),
        Some(listing) if listing.is_empty() => Ok(()),
        Some(listing) if listing.split(|b| *b == 0).any(|name| name == b".memory") => {
            Err(refuse(unknown))
        }
        Some(_) => Err(refuse(
            ".memory/ holds files tracked by the repository; untrack them first.",
        )),
    }
}

/// `refuse_unsafe(link.folder)` and `into_store`'s view of the store folder: its files and whether a killed move
/// left a temporary file.
fn store_folder_files(folder: &Path) -> Result<(), Outcome> {
    let Ok(meta) = std::fs::symlink_metadata(folder) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return Err(refuse(&format!("{} is a symlink", folder.display())));
    }
    if !folder.is_dir() {
        return Err(deferral("a store folder this port does not move into"));
    }
    tree_of(folder).map(|_| ())
}

/// `preflight`: the link must fit its settings file and every name must fit the store; nothing has moved.
fn preflight(link: &Link, files: &[Rel], settings: &Settings) -> Result<String, Outcome> {
    let room = "4 KiB minus 512 bytes of room to grow";
    let fits = |text: &Option<String>| text.as_ref().is_some_and(|t| t.len() <= SETTINGS_LIMIT);
    let text = store::link_text(link, None, settings);
    if !fits(&text) {
        let bare = Link {
            remotes: Vec::new(),
            aliases: Vec::new(),
            ..link.clone()
        };
        if !fits(&store::link_text(&bare, None, settings)) {
            return Err(refuse(&format!(
                "the settings of the project would be larger than {room}, so nothing was moved; shorten its mem-project.yaml."
            )));
        }
        return Err(refuse(&format!(
            "the link of this project is too large for its settings file ({room}): it has {} remotes and {} aliases, so nothing was moved; link with --name <slug> and fewer remotes (remove the remotes of the repository that are not needed).",
            link.remotes.len(),
            link.aliases.len()
        )));
    }
    if let Some(rel) = files
        .iter()
        .find(|rel| rel.iter().any(|part| part.len() > MAX_NAME_BYTES))
    {
        return Err(refuse(&format!(
            "{} has a name longer than {MAX_NAME_BYTES} bytes, so nothing was moved.",
            rel.join("/")
        )));
    }
    text.ok_or_else(|| deferral("a link text this port does not write"))
}

/// The last decisions, which read what the first write needs: the registry and the write lock.
fn writable(req: &Request<'_>, project: &Path) -> Result<(), Outcome> {
    if register::plan(req.env, project, req.today).is_err() {
        return defer_unported("a registry or store this port cannot write");
    }
    if !lock_can_be_taken(req.env) {
        return defer_unported("the write lock cannot be taken");
    }
    Ok(())
}

/// Takes the write lock once to see whether it can be, leaving no folder or file that was not there: a refusal
/// that follows (the merge driver) happens in Python before it takes the lock.
fn lock_can_be_taken(env: &Env) -> bool {
    let lock = config::state_dir(env).map(|folder| (folder.join(write_lock::LOCK_NAME), folder));
    let existed = lock
        .as_ref()
        .map(|(file, folder)| (file.exists(), folder.exists()));
    let taken = write_lock::held_in_state(env, None, || ()).is_ok();
    if let (Some((file, folder)), Some((had_file, had_folder))) = (lock, existed) {
        if !had_file {
            let _ = std::fs::remove_file(file);
        }
        if !had_folder {
            let _ = std::fs::remove_dir(folder);
        }
    }
    taken
}

/// `locations.linked` as `mem projects link` answers it: the link, a recording to make, or the refusal Python raises.
fn resolve_link(
    req: &Request<'_>,
    locations: &Locations<'_>,
    project: &Path,
    local: &Path,
    early: &mut Early,
) -> Result<Option<super::locations::Link>, Outcome> {
    match locations.linked(project) {
        Ok(current) => Ok(current),
        // Python records the link it found in the registry while its tracked-files guard asks where the memories
        // are (`memory_folder`), so the guard then finds them in the store.
        Err(Refusal::Records(link)) => {
            // known now, so a registry this port cannot write is handed over before the merge driver is set
            if register::plan(req.env, project, req.today).is_err() {
                return defer_unported("a registry or store this port cannot write");
            }
            early.records = Some((project.to_path_buf(), link.slug.clone()));
            Ok(Some(link))
        }
        // Python raises from the guard when `.memory/` exists, before the merge driver it sets in a git store;
        // without it, from `_linked_record`, after the driver.
        Err(Refusal::Unreachable(Some(message))) => {
            if std::fs::symlink_metadata(local).is_err() {
                early.driver_for()?;
            }
            Err(refuse_unreachable(&message))
        }
        Err(_) => defer_unported("a link Python resolves by writing a stale flag or a line"),
    }
}

/// The writes Python makes before some of its refusals; `decide` notes them and the caller makes them however it
/// ends, unless it defers.
struct Early {
    /// The project and slug of a link Python resolved by remote and records in the registry.
    records: Option<(PathBuf, String)>,
    store: PathBuf,
    /// The store's clone does not route `projects/*/*.md` to the merge driver: Python sets it up before it links.
    driver: bool,
    /// `.memory/` exists: the guard resolves the link (and records it) before the driver is set.
    local_first: bool,
}

impl Early {
    /// `_merge_driver_ready` is due, unless the clone cannot be told apart from Python's view of it.
    fn driver_for(&mut self) -> Result<(), Outcome> {
        let store = &self.store;
        match sync::projects_routing(store) {
            Routing::NotARepo | Routing::Covered => Ok(()),
            Routing::Unreadable => defer_unported("an attributes file that is not UTF-8"),
            Routing::Missing if !sync::can_route(store) => {
                defer_unported("a git store this port cannot register its merge driver in")
            }
            Routing::Missing => {
                self.driver = true;
                Ok(())
            }
        }
    }
}

fn decide(req: &Request<'_>, early: &mut Early) -> Result<Plan, Outcome> {
    let env = req.env;
    let Some(cwd) = req.cwd else {
        return defer_unported("no working folder");
    };
    if env.get("MEM_SANDBOX") == Some("1") {
        return defer_unported("a sandboxed session");
    }
    let store = writable_store(req.root, env)?;
    early.store.clone_from(&store);
    let Some(data) = data_dir(env) else {
        return defer_unported("no data folder");
    };
    // The read of the link uses the `--root` store the writes go to, as Python's `linked(project, env, store)`.
    let locations = Locations::with_store(env, sandbox::active(env), Some(store.clone()));
    let project = match locations.project_root(cwd, None) {
        Ok(Some(project)) => project,
        Ok(None) => {
            return Err(refuse(NOT_IN_A_PROJECT));
        }
        Err(_) => return defer_unported("a project this port does not resolve"),
    };
    if run_is_busy(&data, &store) {
        return Err(refuse(
            "a capture or curation run is running for this store; try again when it ends.",
        ));
    }
    let local = project.join(super::PROJECT_DIR);
    let (files, _) = local_files(&local)?;
    early.local_first = std::fs::symlink_metadata(&local).is_ok();
    let current = resolve_link(req, &locations, &project, &local, early)?;
    if current.is_none() {
        tracked_guard(&project, &local)?;
    } else if local.join(".git").exists() {
        return defer_unported("a project folder this port does not move");
    }
    early.driver_for()?;
    let remotes = match git_remotes(&project, req.env) {
        Ok(Some(remotes)) => remotes,
        Ok(None) => {
            return Err(refuse(
                "git could not report this repository's remotes; try again.",
            ));
        }
        Err(_) => return defer_unported("remotes git did not report"),
    };
    let Some(links) = store::read_links(&store) else {
        return defer_unported("store projects Python cannot read");
    };
    let aliases: Vec<String> = req.aliases.iter().map(|a| (*a).to_owned()).collect();
    let Some(extra) = store::normalized(req.add_remotes) else {
        return Err(refuse(
            "--add-remote needs a git remote URL such as https://host/owner/repo.",
        ));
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
    let all_remotes: Vec<String> = remotes.iter().chain(&extra).cloned().collect();
    let link = Link {
        remotes: store::joined(&link.remotes, &all_remotes, false),
        aliases: store::joined(&link.aliases, &aliases, true),
        name: req.name.map(str::to_owned).or(link.name),
        ..link
    };
    store_folder_files(&link.folder)?;
    if !link.others.iter().all(settings::plain_setting) {
        return defer_unported("a store settings file this port does not write back");
    }
    let present = files.iter().any(|rel| rel.as_slice() == [PROJECT_FILE]);
    let Some(project_file) = settings::read_local(&local, present) else {
        return defer_unported("a project settings file this port does not read");
    };
    let settings = merged_settings(&link, &project_file)?;
    let text = preflight(&link, &files, &settings)?;
    writable(req, &project)?;
    Ok(Plan {
        project,
        local,
        files,
        was_linked: current.is_some(),
        link,
        text,
        project_file,
    })
}

/// The settings the store's file holds once the project's are merged in.
fn merged_settings(link: &Link, project_file: &Local) -> Result<Settings, Outcome> {
    let added = match project_file {
        Local::Readable { added, .. } => added.as_slice(),
        _ => &[],
    };
    match settings::merged(&link.others, added) {
        Some((entries, _)) => Ok(Settings {
            entries,
            place: link.place,
        }),
        None => defer_unported("settings values this port does not compare"),
    }
}

const NOT_IN_A_PROJECT: &str =
    "not inside a project: no git repository here and MEM_PROJECT is not set.";

/// `_store_for_projects` without any store named.
const NO_STORE: &str = "no store is set; run mem init.";

pub(super) fn refuse(message: &str) -> Outcome {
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
    let listed = |keys: &[String]| {
        if keys.is_empty() {
            "-".to_owned()
        } else {
            keys.join(", ")
        }
    };
    for (rel, merge) in &report.merged {
        let _ = writeln!(
            out,
            "merged\t{rel}\tkept from the store: {}; added from yours: {}",
            listed(&merge.kept),
            listed(&merge.added)
        );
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
    for (rel, keys) in &report.dropped {
        let _ = writeln!(
            err,
            "mem: {rel}: only lifetimes is read from a repository's settings; dropped: {}.",
            keys.join(", ")
        );
    }
    for (rel, merge) in &report.merged {
        for (key, lost, kept) in &merge.dropped {
            let _ = writeln!(
                err,
                "mem: {rel}: your value of {key} was dropped: {lost} (the store's {kept} was kept)."
            );
        }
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
            mover::into_store(&plan.local, folder, &plan.files, &plan.project_file)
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
    let mut early = Early {
        records: None,
        store: PathBuf::new(),
        driver: false,
        local_first: false,
    };
    let answer = decide(req, &mut early);
    if matches!(answer, Err(Outcome::Defer(_))) {
        return answer.map_or_else(|outcome| outcome, |plan| carry_out(req, &plan));
    }
    if let Err(stopped) = make_early_writes(req, &early) {
        return stopped;
    }
    match answer {
        Ok(plan) => carry_out(req, &plan),
        Err(outcome) => outcome,
    }
}

/// The writes `decide` noted, in the order Python makes them: the driver follows the registry when the guard
/// resolved the link (`.memory/` exists), precedes it otherwise (`_linked_record` resolves it).
fn make_early_writes(req: &Request<'_>, early: &Early) -> Result<(), Outcome> {
    let record = || match &early.records {
        Some((project, slug)) => record_found_link(req, project, slug),
        None => Ok(()),
    };
    if early.local_first {
        record()?;
    }
    if early.driver && sync::route_projects(&early.store) != Some(true) {
        return Err(refuse(
            "the merge attributes of the store do not cover projects/; run mem history sync, then try again.",
        ));
    }
    if !early.local_first {
        record()?;
    }
    Ok(())
}

/// `set_registry_link(project, slug)` for the link `mem projects link` found by remote: the project is registered,
/// then flagged. The registry is checked first, so a registry this port cannot write is a deferral that wrote nothing.
fn record_found_link(req: &Request<'_>, project: &Path, slug: &str) -> Result<(), Outcome> {
    if register::plan(req.env, project, req.today).is_err() {
        return defer_unported("a registry or store this port cannot write");
    }
    register::set_link(req.env, project, req.today, slug);
    Ok(())
}
