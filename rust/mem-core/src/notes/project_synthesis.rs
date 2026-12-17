//! `mem project-synthesis add` (`commands/synthesis.py` `_ps_add`, `syntheses/project.py` `write_part`): a part, with
//! the stamp of the commit it was written at, written into one of the four syntheses of a project's memory folder.
//!
//! Native for a call that Python answers with success, and for the refusals it words in `ProjectSynthesisError` (paths,
//! heading, text, a file that does not load: `mem: <message>`, exit 2). The decisions come first and any of them can
//! hand the call to Python: the project and its folders, the text, the secret scan, the paths against the working
//! tree, the symlink guard (`refuse_symlink_chain`, answered `mem: refused: <path> is a symlink`), the plan in `plan.rs`, the git state in `tree.rs`. Then the
//! writes, in Python's order: the folder (a new file only), the file. Python takes no write lock, writes no usage line
//! and refreshes no registry for this command. The warning about uncommitted files comes after the write, from what
//! git said before it (the write touches only the memory folder, which the freshness check leaves out).

mod curation;
mod load;
mod manage;
mod plan;
mod show;
mod tree;

pub use curation::curation_block;
pub use manage::{confirm_part, list_parts};
pub use show::{NamedProject, PartShown, named_project, show_part};

use crate::config::Env;
use crate::files;
use crate::memories::locations::{Locations, Refusal, Resolved};
use crate::memories::{
    Outcome, Unsupported, defer_byte_exact, defer_shape, defer_unported, done, screen_refusing,
};
use crate::platform::files::exists_reads_false;
use crate::platform::safe_io::{self, SafeIoError};
use crate::platform::sandbox;
use crate::py;
use std::cell::Cell;
use std::path::{Path, PathBuf};

const NAMES: [&str; 4] = ["organization", "plans", "pending", "conventions"];
const FOLDER: &str = "syntheses";

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    /// The working folder; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub name: &'a str,
    pub heading: &'a str,
    /// `--paths`, as given.
    pub paths: &'a str,
    pub body_file: &'a str,
    /// Standard input as Python reads it, for a body file `-`; `None` when the caller cannot vouch for the text.
    pub stdin: &'a dyn Fn() -> Option<String>,
    pub today: &'a str,
}

/// `common._memory_body`: UTF-8 text with every line end read as `\n`. `Ok(None)` is standard input this port does
/// not read (a hand-over); `Err` is the message Python's refusal carries for a file that cannot be read.
fn read_body(source: &str, stdin: &dyn Fn() -> Option<String>) -> Result<Option<String>, String> {
    if source == "-" {
        return Ok(stdin());
    }
    let bytes = std::fs::read(source)
        .map_err(|error| files::io_error(Path::new(source), &error).message)?;
    let text = String::from_utf8(bytes).map_err(|error| {
        format!(
            "{source} is not UTF-8 text (invalid byte at offset {})",
            error.utf8_error().valid_up_to()
        )
    })?;
    Ok(Some(py::universal_newlines(&text)))
}

/// The project's memory folder and the working tree its paths are in.
struct Located {
    memory: PathBuf,
    top: PathBuf,
    head: Option<String>,
    /// The registry write Python makes while it finds the linked folder by remote.
    resolved: Resolved,
    recorded: Cell<bool>,
}

impl Located {
    /// Makes the registry write of the resolution, once the call writes (or has printed all it will).
    fn record(&self, env: &Env, today: &str) {
        self.resolved.record(env, today);
        self.recorded.set(true);
    }

    /// The call's answer: a refusal Python gives after it recorded a link found by remote is handed over, so the
    /// registry is written by one side only.
    fn settle(&self, answer: Outcome) -> Outcome {
        if self.resolved.records() && !self.recorded.get() && !matches!(answer, Outcome::Defer(_)) {
            return Outcome::unported(
                "a refusal after a link found by remote, which Python records",
            );
        }
        answer
    }
}

fn locate(env: &Env, cwd: Option<&Path>) -> Result<Located, Outcome> {
    let (Some(cwd), Ok(folders)) = (cwd, Locations::new(env, sandbox::active(env))) else {
        return defer_unported("a place Python resolves differently");
    };
    let Ok(Some(root)) = folders.project_root(cwd, None) else {
        return defer_unported("no project Python resolves without side effects");
    };
    let resolved = match folders.resolve_folder(&root) {
        Ok(resolved) => resolved,
        Err(Refusal::Python(why)) => return defer_shape(Unsupported::new(why)),
        Err(_) => return defer_unported("a linked project whose folder Python cannot reach"),
    };
    let top = tree::worktree(cwd, &root, env);
    let head = tree::head_commit(&top);
    Ok(Located {
        memory: resolved.folder.clone(),
        top,
        head,
        resolved,
        recorded: Cell::new(false),
    })
}

/// `_project_synthesis_context`: the memory folder and working tree of the project `cwd` is in; `Ok(None)` when it
/// is in none (Python says so and stops), `Err` for what this port does not resolve as Python does.
fn locate_project(env: &Env, cwd: &Path) -> Result<Option<(PathBuf, PathBuf)>, &'static str> {
    let Ok(folders) = Locations::new(env, sandbox::active(env)) else {
        return Err("a place Python resolves differently");
    };
    let Ok(root) = folders.project_root(cwd, None) else {
        return Err("a project Python resolves with side effects");
    };
    let Some(root) = root else { return Ok(None) };
    let folder = match folders.memory_folder(&root) {
        Ok(folder) => folder,
        Err(Refusal::Records(_)) => return Err("a link found by remote, which Python records"),
        Err(_) => return Err("a link Python resolves with a write, a line or an error"),
    };
    Ok(Some((folder, tree::worktree(cwd, &root, env))))
}

/// `safe_io.refuse_symlink_chain` of the memory folder and the file: a link anywhere on the way is refused as
/// `mem: refused: <path> is a symlink` (`common.refusal_code`, exit 2), before anything is written.
/// The refusal names a path as `Path::display` prints it, which is pathlib's text only when the path is already in
/// pathlib's form (`/x//y`, `./s` or `C:/s` are not): any other path is Python's to word.
fn refuse_links(memory: &Path, path: &Path) -> Result<(), Outcome> {
    let pathlib_form = |p: &Path| files::path_text(p).as_deref() == p.to_str();
    match safe_io::refuse_symlink_chain(memory, path) {
        Ok(()) => Ok(()),
        Err(SafeIoError::Unsafe(_)) if !(pathlib_form(memory) && pathlib_form(path)) => {
            defer_unported("a linked path Python prints in another form")
        }
        Err(SafeIoError::Unsafe(message)) => {
            Err(done(String::new(), format!("mem: refused: {message}\n"), 2))
        }
        Err(_) => defer_unported("a path whose test fails in a way Python words differently"),
    }
}

/// What may stand where the file goes: a regular file (a part is merged in), or nothing (the file and, if need be,
/// its folder are made). Anything else is Python's to refuse.
fn target_is_usable(memory: &Path, folder: &Path, path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file(),
        Err(_) => match std::fs::symlink_metadata(folder) {
            Ok(meta) => meta.is_dir(),
            Err(_) => std::fs::symlink_metadata(memory).map_or(true, |meta| meta.is_dir()),
        },
    }
}

/// What Python says of a refusal (`mem: <message>`, exit 2), or the hand-over for a shape this port does not judge.
fn answered(refusal: plan::Refusal) -> Outcome {
    match refusal {
        plan::Refusal::Python(message) => done(String::new(), format!("mem: {message}\n"), 2),
        plan::Refusal::Unjudged(why) => Outcome::unported(why),
    }
}

/// `_check_paths` of the working tree `top`: the clean list of paths or Python's refusal. The existence test follows
/// what `Path.exists` ignores. Shared by `add` and `confirm`, which Python also gives the same function.
fn check_paths(top: &Path, listed: &[String]) -> Result<Vec<String>, plan::Refusal> {
    // a drive-relative path (`C:x`) makes Python's join leave the tree: Python's to refuse
    if cfg!(windows) && listed.iter().any(|p| p.contains(':')) {
        return Err("a path Python joins differently".into());
    }
    let Some(tree) = top.file_name().and_then(|name| name.to_str()) else {
        return Err("a working tree whose name Python words differently".into());
    };
    let exists = |p: &str| match std::fs::metadata(top.join(p)) {
        Ok(_) => Ok(true),
        Err(e) if exists_reads_false(&e) => Ok(false),
        Err(_) => Err("a path whose test fails in a way Python words differently"),
    };
    plan::covered(tree, listed, &exists)
}

/// `--paths` as `_check_paths` cleans it, or Python's refusal.
fn covered_paths(top: &Path, arg: &str) -> Result<Vec<String>, Outcome> {
    check_paths(top, &plan::split_paths(arg)).map_err(answered)
}

/// The new text of the file, from what is on disk now.
fn new_text(
    path: &Path,
    name: &str,
    part: &plan::Cleaned,
    block: &[String],
    today: &str,
) -> Result<String, Outcome> {
    if !files::is_file(path) {
        return plan::fresh(name, block, today).or_else(defer_unported);
    }
    let text = std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(text) = text else {
        return defer_unported("a synthesis that cannot be read");
    };
    plan::merged(&format!("{name}.md"), &text, &part.handle, block, today).map_err(answered)
}

/// Runs `mem project-synthesis add`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn add_part(call: &Request) -> Outcome {
    match add(call) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn add(call: &Request) -> Result<Outcome, Outcome> {
    if !NAMES.contains(&call.name) {
        return defer_byte_exact("a name Python refuses");
    }
    let located = locate(call.env, call.cwd)?;
    Ok(located.settle(add_located(call, &located).unwrap_or_else(|answer| answer)))
}

fn add_located(call: &Request, located: &Located) -> Result<Outcome, Outcome> {
    let Located {
        memory, top, head, ..
    } = located;
    let body = match read_body(call.body_file, call.stdin) {
        Ok(Some(body)) => body,
        Ok(None) => return defer_unported("a standard input this port does not read"),
        Err(why) => {
            return Ok(done(
                String::new(),
                format!("mem: cannot read the body: {why}\n"),
                2,
            ));
        }
    };
    let paths = covered_paths(top, call.paths)?;
    screen_refusing(
        call.env,
        (&[call.heading, &body], &[]),
        "synthesis",
        false,
        false,
    )?;
    let folder = memory.join(FOLDER);
    let path = folder.join(format!("{}.md", call.name));
    refuse_links(memory, &path)?;
    if !target_is_usable(memory, &folder, &path) {
        return defer_unported("a path Python refuses or cannot make");
    }
    let part = plan::clean_part(call.heading, &body).map_err(answered)?;
    let block = plan::block(&part, &paths, call.today, head.as_deref());
    let text = new_text(&path, call.name, &part, &block, call.today)?;
    located.record(call.env, call.today);
    if let Err(error) = write(&folder, &path, &text) {
        return Ok(done(
            String::new(),
            format!("mem: {}\n", files::io_error(&error.0, &error.1).message),
            1,
        ));
    }
    // after the write, as `covers_uncommitted` in Python: the written file may lie under a covered path
    let uncommitted = head
        .as_deref()
        .is_some_and(|h| tree::changed(top, h, &paths));
    let reference = format!("p:{}#{}", call.name, part.handle);
    let warning = if uncommitted {
        stale_warning(&reference)
    } else {
        String::new()
    };
    Ok(done(format!("{reference}\n"), warning, 0))
}

/// `_warn_uncommitted`.
fn stale_warning(reference: &str) -> String {
    format!(
        "mem: {reference} covers files with uncommitted changes; it will read possibly stale until you confirm it after committing.\n"
    )
}

/// The side effects in Python's order: the folder (only for a file that is not there yet), then the file.
fn write(folder: &Path, path: &Path, text: &str) -> Result<(), (PathBuf, std::io::Error)> {
    if !files::is_file(path) {
        std::fs::create_dir_all(folder).map_err(|e| (folder.to_path_buf(), e))?;
    }
    safe_io::replace_file(path, text.as_bytes(), None).map_err(|e| (path.to_path_buf(), e))
}
