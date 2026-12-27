//! `mem project-synthesis add` (`commands/synthesis.py` `_ps_add`, `syntheses/project.py` `write_part`): a part, with
//! the stamp of the commit it was written at, written into one of the four syntheses of a project's memory folder.
//!
//! A refusal (paths, heading, text, a file that does not load) is `mem: <message>`, exit 2. The decisions come first:
//! the project and its folders, the text, the secret scan, the paths against the working tree, the symlink guard
//! (`refuse_symlink_chain`), the plan in `plan.rs`, the git state in `tree.rs`. Then the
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
use crate::memories::locations::{Locations, Refusal};
use crate::memories::{Outcome, done, screen_refusing};
use crate::platform::files::exists_reads_false;
use crate::platform::safe_io;
use crate::platform::sandbox;
use crate::py;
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
    /// Standard input, for a body file `-`; `None` when it is not text.
    pub stdin: &'a dyn Fn() -> Option<String>,
    pub today: &'a str,
}

/// `common._memory_body`: UTF-8 text with every line end read as `\n`; `Err` says why it cannot be read.
fn read_body(source: &str, stdin: &dyn Fn() -> Option<String>) -> Result<String, String> {
    if source == "-" {
        return stdin().ok_or_else(|| "standard input is not UTF-8 text".to_owned());
    }
    let bytes = std::fs::read(source)
        .map_err(|error| files::io_error(Path::new(source), &error).message)?;
    let text = String::from_utf8(bytes).map_err(|error| {
        format!(
            "{source} is not UTF-8 text (invalid byte at offset {})",
            error.utf8_error().valid_up_to()
        )
    })?;
    Ok(py::universal_newlines(&text))
}

/// The project's memory folder and the working tree its paths are in.
struct Located {
    memory: PathBuf,
    top: PathBuf,
    head: Option<String>,
}

/// Why there is no project to work on.
enum Unlocated {
    /// The session is in no project.
    NoProject,
    /// `mem: <message>` and the exit status.
    Refused(String, i32),
}

/// `_project_synthesis_context`: the memory folder and working tree of the project `cwd` is in. A link found by
/// remote is recorded in the registry on the way.
fn project_folders(env: &Env, cwd: &Path) -> Result<(PathBuf, PathBuf), Unlocated> {
    let refused = |why: Refusal| match why {
        Refusal::Unreachable(Some(message)) => Unlocated::Refused(message, 1),
        Refusal::Python(why) => Unlocated::Refused(format!("cannot resolve the project: {why}"), 2),
        Refusal::Unreachable(None) | Refusal::Records(_) => {
            Unlocated::Refused("cannot resolve the project's memory folder".to_owned(), 1)
        }
    };
    let folders = Locations::new(env, sandbox::active(env)).map_err(refused)?;
    let root = folders
        .project_root(cwd, None)
        .map_err(refused)?
        .ok_or(Unlocated::NoProject)?;
    let memory = folders.memory_folder(&root).map_err(refused)?;
    Ok((memory, tree::worktree(cwd, &root, env)))
}

fn locate(env: &Env, cwd: Option<&Path>) -> Result<Located, Outcome> {
    let Some(cwd) = cwd else {
        return Err(refusal("cannot read the working folder", 2));
    };
    let (memory, top) = project_folders(env, cwd).map_err(|why| match why {
        Unlocated::NoProject => refusal("not inside a project", 2),
        Unlocated::Refused(message, code) => refusal(&message, code),
    })?;
    let head = tree::head_commit(&top);
    Ok(Located { memory, top, head })
}

/// `mem: <message>` on stderr and the exit code of a refusal.
fn refusal(message: &str, code: i32) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), code)
}

/// A link anywhere from the memory folder to the file is refused before anything is written.
fn refuse_links(memory: &Path, path: &Path) -> Result<(), Outcome> {
    safe_io::refuse_symlink_chain(memory, path)
        .map_err(|why| refusal(&format!("refused: {why}"), 2))
}

/// What may stand where the file goes: a regular file (a part is merged in), or nothing (the file and, if need be,
/// its folder are made). Anything else is refused.
fn target_is_usable(memory: &Path, folder: &Path, path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file(),
        Err(_) => match std::fs::symlink_metadata(folder) {
            Ok(meta) => meta.is_dir(),
            Err(_) => std::fs::symlink_metadata(memory).map_or(true, |meta| meta.is_dir()),
        },
    }
}

/// `_check_paths` of the working tree `top`: the clean list of paths or why one is refused. Shared by `add` and
/// `confirm`.
fn check_paths(top: &Path, listed: &[String]) -> Result<Vec<String>, String> {
    // a drive-relative path (`C:x`) would leave the tree
    if cfg!(windows)
        && let Some(path) = listed.iter().find(|p| p.contains(':'))
    {
        return Err(format!(
            "invalid path {}: relative, `/`-separated",
            py::repr::repr(path)
        ));
    }
    let tree = top
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let exists = |p: &str| match std::fs::metadata(top.join(p)) {
        Ok(_) => Ok(true),
        Err(e) if exists_reads_false(&e) => Ok(false),
        Err(e) => Err(format!("cannot check the path {}: {e}", py::repr::repr(p))),
    };
    plan::covered(tree.as_deref().unwrap_or_default(), listed, &exists)
}

/// `--paths` as `_check_paths` cleans it.
fn covered_paths(top: &Path, arg: &str) -> Result<Vec<String>, Outcome> {
    check_paths(top, &plan::split_paths(arg)).map_err(|why| refusal(&why, 2))
}

/// The text of a synthesis file as it is on disk.
fn file_text(path: &Path) -> Result<String, String> {
    let shown = path.display();
    let bytes = std::fs::read(path).map_err(|error| format!("{shown} cannot be read: {error}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{shown} is not UTF-8 text"))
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
        return Ok(plan::fresh(name, block, today));
    }
    let text = file_text(path).map_err(|why| refusal(&why, 1))?;
    plan::merged(&format!("{name}.md"), &text, &part.handle, block, today)
        .map_err(|why| refusal(&why, 2))
}

/// Runs `mem project-synthesis add`: the answer.
#[must_use]
pub fn add_part(call: &Request) -> Outcome {
    match add(call) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn add(call: &Request) -> Result<Outcome, Outcome> {
    if !NAMES.contains(&call.name) {
        return Err(refusal(
            &format!(
                "unknown project synthesis {}; use one of: {}",
                py::repr::repr(call.name),
                NAMES.join(", ")
            ),
            2,
        ));
    }
    let located = locate(call.env, call.cwd)?;
    add_located(call, &located)
}

fn add_located(call: &Request, located: &Located) -> Result<Outcome, Outcome> {
    let Located { memory, top, head } = located;
    let body = read_body(call.body_file, call.stdin)
        .map_err(|why| refusal(&format!("cannot read the body: {why}"), 2))?;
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
        return Err(refusal(
            &format!(
                "{} is not a file, or its folder is not a folder; move it away",
                path.display()
            ),
            2,
        ));
    }
    let part = plan::clean_part(call.heading, &body).map_err(|why| refusal(&why, 2))?;
    let block = plan::block(&part, &paths, call.today, head.as_deref());
    let text = new_text(&path, call.name, &part, &block, call.today)?;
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
