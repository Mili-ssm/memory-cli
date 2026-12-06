//! `mem remember` for the project scope without sessions (`commands/memory/remember.py::_remember`,
//! `memories/write.py::write_memory`): write a new memory in the project's folder, say where, and name the memories
//! that look like it.
//!
//! The command runs in Python's order under the write lock: the refusals that print, the load, the identical-claim
//! check, the `.git/info/exclude` line, the one new file, the registry refresh, the usage line. A call this port
//! cannot answer the way Python does (a session source, a transcript origin, the global scope, a text the secret
//! scan may refuse, a project the store links by its remote, settings Python reports problems about) is decided
//! before the first write and returns [`Outcome::Defer`] with the lock released. Every choice is made before the
//! body file is read, and a body file that is not a regular file (standard input, a FIFO) defers up front, because
//! Python could not read it again.
//!
//! Two situations defer more than they look: a non-empty `link-remotes` file defers every call (linking a project
//! by its remote is not native yet), and one live memory in the folder with text outside the `STABLE` allowlist of
//! `text.rs` defers every project write in that folder.

mod text;

use super::confirm::lifetimes::load_for;
use super::confirm::{STORE_MARKER, inside, plus_days};
use super::{
    Memory, Outcome, PROJECT_DIR, REACHES, Scope, WEIGHTS, load_memories, locations, valid_topic,
};
use crate::config::{self, Env};
use crate::files;
use crate::frontmatter;
use crate::memories::KINDS;
use crate::memories::search::Folders;
use crate::platform::write_lock::{self, LockError};
use crate::py::{is_space, strip};
use crate::session::register;
use crate::usage::{self, Json};
use crate::yaml::{self, Layout, Value};
use std::fmt::Write as _;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use text::{readable, related};

pub use text::{may_hold_secret, same_claim, slug_of, uncertain, words};

const LINK_REMOTES: &str = "link-remotes";
const EXCLUDE_LINES: [&str; 4] = [".memory/", ".memory", "/.memory/", "/.memory"];

/// What the command is asked: the options as typed.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    /// The store folder (`--root`, `MEM_STORE`, ...) when it is one.
    pub store: Option<&'a Path>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    pub kind: &'a str,
    pub claim: &'a str,
    pub context: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub reach: Option<&'a str>,
    pub weight: Option<&'a str>,
    /// `--body-file`: a path; `-` (standard input) is never native.
    pub body_file: Option<&'a str>,
    pub force: bool,
    pub owner_approved: bool,
}

fn defer<T>(why: &str) -> Result<T, Outcome> {
    Err(Outcome::Defer(why.to_owned()))
}

fn refused(message: &str, code: i32) -> Outcome {
    Outcome::Done {
        stdout: String::new(),
        stderr: format!("{message}\n"),
        code,
    }
}

/// `" ".join(text.split())`.
fn collapsed(text: &str) -> String {
    text.split(is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text of `--body-file` as `common._memory_body` reads it: universal newlines. A file this port cannot read
/// as Python does goes to Python.
/// The body file as a path to read later. Only a regular file can be read again by Python after a deferral:
/// standard input, a FIFO, a device or `/dev/fd/*` would reach it empty, so they defer before any read.
fn body_path_of(path: Option<&str>) -> Result<Option<&str>, Outcome> {
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    if path == "-" {
        return defer("a body on standard input");
    }
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return defer("a body file that is not a regular file");
    }
    Ok(Some(path))
}

fn read_body(path: Option<&str>) -> Result<String, Outcome> {
    let Some(path) = path else {
        return Ok(String::new());
    };
    let Ok(bytes) = std::fs::read(path) else {
        return defer("a body that cannot be read");
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer("a body that is not UTF-8");
    };
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// The frontmatter of the new file, in `write._RENDER_ORDER`.
fn record(
    call: &Call,
    claim: &str,
    context: Option<&str>,
    end: Option<&str>,
) -> Vec<(Value, Value)> {
    let text = |value: &str| Value::Str(value.to_owned());
    let mut meta = vec![
        (text("kind"), text(call.kind)),
        (text("claim"), text(claim)),
        (text("created"), text(call.today)),
        (text("observed"), Value::Int("1".to_owned())),
        (text("status"), text("active")),
    ];
    let optional = [
        ("context", context),
        ("valid_until", end),
        ("reach", call.reach),
        ("weight", call.weight),
        ("topic", call.topic.filter(|topic| !topic.is_empty())),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            meta.push((text(key), text(value)));
        }
    }
    meta
}

/// What the call does to `.git/info/exclude`.
enum Exclude {
    Nothing,
    /// The read or the write failed: the warning is printed.
    Failed,
    Write(PathBuf, String),
}

/// `ensure_excluded` for a project whose memories are in its own `.memory/`, up to the write.
fn plan_exclude(project: &Path, folder: &Path) -> Result<Exclude, Outcome> {
    if folder.parent() != Some(project) || project.join(PROJECT_DIR).exists() {
        return Ok(Exclude::Nothing);
    }
    let Some(common) = locations::common_dir(project) else {
        return Ok(Exclude::Nothing);
    };
    let exclude = common.join("info").join("exclude");
    let existing = if exclude.exists() {
        match std::fs::read(&exclude) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text.replace("\r\n", "\n").replace('\r', "\n"),
                Err(_) => return defer("an exclude file that is not UTF-8"),
            },
            Err(_) => return Ok(Exclude::Failed),
        }
    } else {
        String::new()
    };
    if existing
        .lines()
        .any(|line| EXCLUDE_LINES.contains(&strip(line)))
    {
        return Ok(Exclude::Nothing);
    }
    let separator = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(Exclude::Write(
        exclude,
        format!("{existing}{separator}{PROJECT_DIR}/\n"),
    ))
}

fn write_exclude(path: &Path, text: &str) -> bool {
    let made = path
        .parent()
        .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok());
    made && std::fs::write(path, text).is_ok()
}

/// The new file, named after the claim, `-2`, `-3` ... while the name is taken; the handle and its path.
fn create(folder: &Path, claim: &str, rendered: &str) -> Result<(String, PathBuf), std::io::Error> {
    let base = slug_of(claim);
    let (mut handle, mut n) = (base.clone(), 1);
    loop {
        let path = folder.join(format!("{handle}.md"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(rendered.as_bytes())?;
                return Ok((handle, path));
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                n += 1;
                handle = format!("{base}-{n}");
            }
            Err(error) => return Err(error),
        }
    }
}

/// The path as the command prints it: inside the project, or inside the store for a linked folder.
fn shown(path: &Path, project: &Path, folder: &Path) -> String {
    let base = if folder.parent() == Some(project) {
        Some(project)
    } else {
        folder.parent().and_then(Path::parent)
    };
    let relative = base.and_then(|base| path.strip_prefix(base).ok());
    match relative {
        Some(relative) => relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        None => path.display().to_string(),
    }
}

struct Plan {
    project: PathBuf,
    folder: PathBuf,
    claim: String,
    rendered: String,
    registry: Option<register::Planned>,
}

/// `lines` of the related memories on stderr.
fn related_lines(found: &[&Memory]) -> String {
    if found.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "related memories (if one is the same, run \"mem observe m:<handle>\"; if one says the opposite, keep both):\n",
    );
    for r in found {
        let _ = writeln!(
            out,
            "m:{}\t[{}, observed {}, {}]\t{}",
            r.handle,
            r.kind,
            r.observed,
            r.created.as_deref().unwrap_or("?"),
            r.claim
        );
    }
    out
}

/// Everything up to the first write: the refusals Python prints, and every reason to hand the call over.
fn prepare(call: &Call, folders: &Folders) -> Result<Plan, Outcome> {
    let claim = collapsed(call.claim);
    if claim.is_empty() {
        return Err(refused("mem: the claim is empty.", 2));
    }
    if uncertain(&claim) {
        return defer("a claim with characters whose Unicode tables may differ");
    }
    let context = call.context.map(collapsed).filter(|text| !text.is_empty());
    if let Some(topic) = call.topic.filter(|topic| !topic.is_empty())
        && !valid_topic(topic)
    {
        return Err(refused(
            "mem: the topic must be one or two lowercase words, at most 24 characters, not \"other\".",
            2,
        ));
    }
    let Ok(Some(project)) = folders.project_root(call.cwd, None) else {
        return defer("no project Python resolves without side effects");
    };
    let Ok(folder) = folders.memory_folder(&project) else {
        return defer("a linked project folder");
    };
    if call.store.is_some_and(|store| {
        !store.join(STORE_MARKER).is_file() && (inside(&project, store) || inside(&folder, store))
    }) {
        return defer("a read-only store");
    }
    if matches!(call.kind, "finding" | "document") {
        return Err(refused(
            &format!("mem: a {} needs at least one --source.", call.kind),
            2,
        ));
    }
    let body_path = body_path_of(call.body_file)?;
    let links = config::config_dir(call.env).map(|base| base.join(LINK_REMOTES));
    if call.env.get("MEM_PROJECT").is_none()
        && links
            .and_then(|file| std::fs::metadata(file).ok())
            .is_some_and(|meta| meta.len() > 0)
    {
        return defer("a link-remotes file the project may be linked by");
    }
    let Some(lifetimes) = load_for(call.env, call.store, Some(&folder), Scope::Project) else {
        return defer("settings Python reports problems about");
    };
    let end = match lifetimes.of(call.kind) {
        Some(days) => match plus_days(call.today, days) {
            Some(end) => Some(end),
            None => return defer("an end date past the year 9999"),
        },
        None => None,
    };
    if files::is_link(&folder) || (folder.exists() && !folder.is_dir()) {
        return defer("a memory folder Python refuses or cannot create");
    }
    let meta = record(call, &claim, context.as_deref(), end.as_deref());
    let Ok(head) = yaml::dump(&Value::Map(meta), Layout::Block) else {
        return defer("a record whose YAML this port does not write");
    };
    let Ok(registry) = register::plan(call.env, &project, call.today) else {
        return defer("a registry of projects this port cannot write back");
    };
    // The body is read last: every other reason to hand the call over is settled first.
    let body = read_body(body_path)?;
    let texts = [claim.as_str(), context.as_deref().unwrap_or(""), &body];
    if may_hold_secret(&texts) {
        return defer("a text the secret scan may refuse");
    }
    let body = if body.is_empty() || body.ends_with('\n') {
        body
    } else {
        body + "\n"
    };
    let rendered = frontmatter::join(&head, &body, None);
    Ok(Plan {
        project,
        folder,
        claim,
        rendered,
        registry,
    })
}

fn same_claims<'a>(live: &[&'a Memory], claim: &str) -> Vec<&'a Memory> {
    live.iter()
        .copied()
        .filter(|memory| same_claim(&memory.claim, claim))
        .collect()
}

/// The duplicate refusal: each memory with the claim, then the advice.
fn duplicates(same: &[&Memory]) -> Outcome {
    let mut stderr = String::new();
    for m in same {
        let _ = writeln!(stderr, "m:{}\t{}", m.handle, m.claim);
    }
    let _ = writeln!(
        stderr,
        "mem: a memory with the same claim exists; run \"mem observe m:{}\" if it is the same, or repeat with --force to write a new one.",
        same[0].handle
    );
    Outcome::Done {
        stdout: String::new(),
        stderr,
        code: 3,
    }
}

fn apply(call: &Call, plan: &Plan) -> Result<Outcome, Outcome> {
    let existing = load_memories(&plan.folder, Scope::Project);
    let live: Vec<&Memory> = existing.iter().filter(|m| m.is_live(call.today)).collect();
    if live.iter().any(|m| {
        uncertain(&m.claim) || m.context.as_deref().is_some_and(uncertain) || uncertain(&m.body)
    }) {
        return defer("a memory with characters whose Unicode tables may differ");
    }
    if !call.force {
        let same = same_claims(&live, &plan.claim);
        if !same.is_empty() {
            return Ok(duplicates(&same));
        }
    }
    let Some(found) = related(&readable(&live), &plan.claim) else {
        return defer("a count this port cannot order");
    };
    let exclude = plan_exclude(&plan.project, &plan.folder)?;
    let exclude_failed = match exclude {
        Exclude::Nothing => false,
        Exclude::Failed => true,
        Exclude::Write(path, text) => !write_exclude(&path, &text),
    };
    let written = std::fs::create_dir_all(&plan.folder)
        .and_then(|()| create(&plan.folder, &plan.claim, &plan.rendered));
    let (handle, path) = match written {
        Ok(done) => done,
        Err(error) => {
            return Ok(refused(
                &format!("mem: {}", files::io_error(&plan.folder, &error).text()),
                2,
            ));
        }
    };
    if plan.registry.is_some()
        && let Ok(Some(planned)) = register::plan(call.env, &plan.project, call.today)
        && planned.changes()
    {
        let _ = register::write(&planned); // a failure never changes what the command prints
    }
    let mut stderr = String::new();
    if exclude_failed {
        stderr.push_str(
            "mem: could not add .memory/ to .git/info/exclude; the folder may appear in git status.\n",
        );
    }
    stderr.push_str(&related_lines(&found));
    let mut entry = vec![
        ("cmd", Json::Str("remember".to_owned())),
        ("scope", Json::Str("project".to_owned())),
    ];
    if call.owner_approved {
        entry.push(("owner_approved", Json::Bool(true)));
    }
    usage::log_usage(
        call.store,
        &entry,
        call.env,
        &usage::utc_stamp(call.env),
        Some(call.cwd),
    );
    Ok(Outcome::Done {
        stdout: format!(
            "m:{handle}\t{}\n",
            shown(&path, &plan.project, &plan.folder)
        ),
        stderr,
        code: 0,
    })
}

fn decide(call: &Call) -> Outcome {
    let attempt = || -> Result<Outcome, Outcome> {
        if !KINDS.contains(&call.kind)
            || call.reach.is_some_and(|reach| !REACHES.contains(&reach))
            || call.weight.is_some_and(|weight| !WEIGHTS.contains(&weight))
        {
            return defer("a value the parser refuses");
        }
        let Ok(folders) = Folders::new(call.env) else {
            return defer("a location Python resolves with side effects");
        };
        let plan = prepare(call, &folders)?;
        apply(call, &plan)
    };
    attempt().unwrap_or_else(|outcome| outcome)
}

/// Runs the command under the write lock. Nothing is written when the answer is [`Outcome::Defer`].
#[must_use]
pub fn run(call: &Call) -> Outcome {
    match write_lock::held_in_state(call.env, None, || decide(call)) {
        Ok(outcome) => outcome,
        Err(LockError::Busy(busy)) => Outcome::Done {
            stdout: String::new(),
            stderr: format!("mem: {busy}\n"),
            code: write_lock::BUSY_EXIT,
        },
        Err(LockError::Io(_) | LockError::NoStateFolder) => {
            Outcome::Defer("the write lock cannot be taken".to_owned())
        }
    }
}

#[cfg(test)]
mod tests;
