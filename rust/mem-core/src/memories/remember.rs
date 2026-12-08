//! `mem remember` for a project or the global scope (`commands/memory/remember.py::_remember`,
//! `memories/write.py::write_memory`; what a transcript origin adds is in `transcript.rs`): write a new memory in the folder, say where, and name the
//! memories that look like it.
//!
//! The command runs in Python's order under the write lock: the refusals that print, the load, the identical-claim
//! check, the `.git/info/exclude` line (project), the forbidden-terms list when it is missing (global), the one new
//! file, the registry refresh (project), the usage line. A call this port cannot answer the way Python does (a
//! transcript origin with an end date, or whose claim a record from a transcript already holds, a text a scan refuses or cannot vouch for, a global write while the settle flag may start a
//! run, a project the store links by its remote, settings Python reports problems about) is decided before the
//! first write and returns [`Outcome::Defer`] with the lock released. Every choice is made before the body file is
//! read, and a body file that is not a regular file (standard input, a FIFO) defers up front, because Python
//! could not read it again.
//!
//! Two situations defer more than they look: a non-empty `link-remotes` file defers every project call without an
//! origin (linking a project by its remote is not native yet), and one live memory in the folder with text outside
//! the `STABLE` allowlist of `text.rs` defers every write in that folder.

mod fields;
mod screen;
mod text;
mod transcript;

use super::command::lifetimes::{Lifetimes, load_for};
use super::command::screen::Screened;
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, plan_registry, plus_days,
    refresh_registry, run_locked, strict_date,
};
use super::model::short_is_backed;
use super::{
    MANUAL, Memory, ORIGINS, PROJECT_DIR, REACHES, Scope, WEIGHTS, load_memories, locations,
    valid_short, valid_topic,
};
use crate::config::{self, Env};
use crate::files;
use crate::frontmatter;
use crate::memories::KINDS;
use crate::memories::locations::register;
use crate::memories::search::Folders;
use crate::py::{line_count, squash, strip, universal_newlines};
use crate::usage::Json;
use crate::yaml::{self, Layout, Value};
use fields::stored_sources;
use screen::{Texts, screen};
use std::fmt::Write as _;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use text::{readable, related};

pub use text::{may_hold_secret, same_claim, slug_of, uncertain, words};

const LINK_REMOTES: &str = "link-remotes";
const SETTLE_FLAG: &str = "MEM_SETTLE_AUTO";
const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];
const SHORT_LIMIT: usize = 120;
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
    /// The folder the memory goes to: the project's, or with `--global` the global one.
    pub scope: Scope,
    /// `--source`, each as typed.
    pub sources: &'a [&'a str],
    pub origin: Option<&'a str>,
    pub short: Option<&'a str>,
    pub user_read: bool,
    pub outcome: Option<&'a str>,
    /// `--seen-on`: a date as typed.
    pub seen_on: Option<&'a str>,
    /// `--until` or `--valid-until`: a date as typed.
    pub until: Option<&'a str>,
}

fn refused(message: &str, code: i32) -> Outcome {
    done(String::new(), format!("{message}\n"), code)
}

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

/// The text of `--body-file` as `common._memory_body` reads it: universal newlines. A file this port cannot read
/// as Python does goes to Python.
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
    Ok(universal_newlines(&text))
}

/// What the options settle for the new file besides the claim.
struct Fields {
    end: End,
    sources: Vec<String>,
    log: Vec<String>,
    short: Option<String>,
    /// The release date and triage a record from a transcript gets from its standing.
    released: Option<String>,
    triage: Option<&'static str>,
}

/// The end date of the memory: chosen by hand (`--until`, marked `manual`), or the lifetime of its kind.
struct End {
    date: Option<String>,
    manual: bool,
}

/// The frontmatter of the new file, in `write._RENDER_ORDER`: a key is written when its value is set.
fn record(call: &Call, claim: &str, context: Option<&str>, fields: &Fields) -> Vec<(Value, Value)> {
    let text = |value: &str| Value::Str(value.to_owned());
    let list = |items: &[String]| Value::List(items.iter().map(|item| text(item)).collect());
    let mut meta = vec![
        (text("kind"), text(call.kind)),
        (text("claim"), text(claim)),
        (text("created"), text(call.today)),
        (text("observed"), Value::Int("1".to_owned())),
        (text("status"), text("active")),
    ];
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            meta.push((text(key), value));
        }
    };
    let some = |value: Option<&str>| value.map(text);
    put("context", some(context));
    put("valid_until", some(fields.end.date.as_deref()));
    put("valid_until_set", some(fields.end.manual.then_some(MANUAL)));
    put(
        "sources",
        (!fields.sources.is_empty()).then(|| list(&fields.sources)),
    );
    put("origin", some(call.origin));
    put("reach", some(call.reach));
    put("weight", some(call.weight));
    put("triage", some(fields.triage));
    put("released", some(fields.released.as_deref()));
    put("short", some(fields.short.as_deref()));
    let by_model = fields.short.is_some() && !call.user_read;
    put("short_by", some(by_model.then_some("model")));
    put("topic", some(call.topic.filter(|topic| !topic.is_empty())));
    put("log", (!fields.log.is_empty()).then(|| list(&fields.log)));
    let version = fields
        .short
        .as_ref()
        .map(|short| format!("{} {short}", call.today));
    put("versions", version.map(|version| list(&[version])));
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
                Ok(text) => universal_newlines(&text),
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

/// The path as the command prints it: inside the folder for the global scope, inside the project, or inside the
/// store for a linked folder.
fn shown(path: &Path, project: Option<&Path>, folder: &Path) -> String {
    let base = match project {
        None => Some(folder),
        Some(project) if folder.parent() == Some(project) => Some(project),
        Some(_) => folder.parent().and_then(Path::parent),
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

/// Where the memory goes: the project (and its folder), or the global folder.
struct Target {
    scope: Scope,
    /// The project root, for a project memory.
    project: Option<PathBuf>,
    folder: PathBuf,
}

struct Plan {
    target: Target,
    claim: String,
    rendered: String,
    registry: Option<register::Planned>,
    screened: Screened,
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

/// The claim, context and short form as stored.
struct Stored {
    claim: String,
    context: Option<String>,
    short: Option<String>,
}

/// The refusals Python prints for the text of the call, which read nothing; and the claim, context and short form
/// as stored.
fn refusals(call: &Call) -> Result<Stored, Outcome> {
    let claim = squash(call.claim);
    if claim.is_empty() {
        return Err(refused("mem: the claim is empty.", 2));
    }
    if uncertain(&claim) {
        return defer("a claim with characters whose Unicode tables may differ");
    }
    let context = call.context.map(squash).filter(|text| !text.is_empty());
    if call.short.is_some_and(|short| line_count(short) > 1) {
        return Err(refused(
            "mem: the short form must be one line: it has a line break.",
            2,
        ));
    }
    let short = call.short.map(squash);
    if short
        .as_deref()
        .is_some_and(|short| !short.is_empty() && !valid_short(short))
    {
        return Err(refused(
            &format!("mem: the short form must be one line of at most {SHORT_LIMIT} characters."),
            2,
        ));
    }
    if let Some(topic) = call.topic.filter(|topic| !topic.is_empty())
        && !valid_topic(topic)
    {
        return Err(refused(
            "mem: the topic must be one or two lowercase words, at most 24 characters, not \"other\".",
            2,
        ));
    }
    if call.user_read && short.is_none() {
        return Err(refused(
            "mem: --user-read goes with --short: it says the owner read that text.",
            2,
        ));
    }
    let short = short.filter(|short| !short.is_empty());
    if let Some(short) = &short
        && !call.user_read
        && !short_is_backed(&claim, short)
    {
        return defer("a short form Python refuses or whose words this port cannot read");
    }
    Ok(Stored {
        claim,
        context,
        short,
    })
}

/// The project and its memory folder, unless Python resolves them with side effects or the store is read-only.
fn locate_project(call: &Call, folders: &Folders) -> Result<Target, Outcome> {
    let Ok(Some(project)) = folders.project_root(call.cwd, None) else {
        return defer("no project Python resolves without side effects");
    };
    let Ok(folder) = folders.memory_folder(&project) else {
        return defer("a linked project folder");
    };
    if in_read_only_store(call.store, &[&project, &folder]) {
        return defer("a read-only store");
    }
    Ok(Target {
        scope: Scope::Project,
        project: Some(project),
        folder,
    })
}

/// The global folder, refused as Python refuses when there is none or it lies in a read-only store.
fn locate_global(call: &Call, folders: &Folders) -> Result<Target, Outcome> {
    let Ok(root) = folders.memories_root(call.store) else {
        return defer("a global folder Python resolves differently");
    };
    let Some(folder) = root else {
        return Err(refused(
            "mem: no folder for global memories: set the plugin's \"memories\" option, or MEM_MEMORIES, or use a store made with \"mem init\".",
            2,
        ));
    };
    if in_read_only_store(call.store, &[&folder]) {
        return Err(refused(
            "mem: the memories folder is inside the store, which is read-only: it has no mem-store.yaml.",
            2,
        ));
    }
    Ok(Target {
        scope: Scope::Global,
        project: None,
        folder,
    })
}

/// The refusals of `_remember_check_options`: a case needs its session, a day is not in the future, a kind that
/// needs a source has one. (Only values the parser takes get here: see `settle`.)
fn check_options(call: &Call) -> Result<(), Outcome> {
    if call.sources.is_empty() && (call.outcome.is_some() || call.seen_on.is_some()) {
        return Err(refused("mem: --outcome and --seen-on need --source.", 2));
    }
    if call.seen_on.is_some_and(|on| on > call.today) {
        return Err(refused("mem: --seen-on cannot be later than today.", 2));
    }
    if matches!(call.kind, "finding" | "document") && call.sources.is_empty() {
        return Err(refused(
            &format!("mem: a {} needs at least one --source.", call.kind),
            2,
        ));
    }
    Ok(())
}

/// What the checks that read the filesystem and the settings settle.
struct Checked<'a> {
    body_path: Option<&'a str>,
    end: End,
    lifetimes: Lifetimes,
}

/// The reasons to hand the call over that need a read: the body file, `link-remotes`, the settings, the folder.
fn check_files<'a>(call: &Call<'a>, target: &Target) -> Result<Checked<'a>, Outcome> {
    let body_path = body_path_of(call.body_file)?;
    // `_remember_auto_link` runs for a project call that names no origin (a typed `mem remember`)
    let links = config::config_dir(call.env).map(|base| base.join(LINK_REMOTES));
    if target.project.is_some()
        && call.origin.is_none()
        && call.env.get("MEM_PROJECT").is_none()
        && links
            .and_then(|file| std::fs::metadata(file).ok())
            .is_some_and(|meta| meta.len() > 0)
    {
        return defer("a link-remotes file the project may be linked by");
    }
    let project_folder = target.project.is_some().then_some(target.folder.as_path());
    let Some(lifetimes) = load_for(call.env, call.store, project_folder, target.scope) else {
        return defer("settings Python reports problems about");
    };
    let end = if let Some(date) = call.until {
        End {
            date: Some(date.to_owned()),
            manual: true,
        }
    } else {
        let date = match lifetimes.of(call.kind) {
            Some(days) => match plus_days(call.today, days) {
                Some(end) => Some(end),
                None => return defer("an end date past the year 9999"),
            },
            None => None,
        };
        End {
            date,
            manual: false,
        }
    };
    if files::is_link(&target.folder) || (target.folder.exists() && !target.folder.is_dir()) {
        return defer("a memory folder Python refuses or cannot create");
    }
    Ok(Checked {
        body_path,
        end,
        lifetimes,
    })
}

/// The YAML head of the new file.
fn render_head(
    call: &Call,
    claim: &str,
    context: Option<&str>,
    fields: &Fields,
) -> Result<String, Outcome> {
    let meta = record(call, claim, context, fields);
    yaml::dump(&Value::Map(meta), Layout::Block)
        .or_else(|_| defer("a record whose YAML this port does not write"))
}

/// The whole new file, once the scans have cleared its texts.
fn join(head: &str, body: String) -> String {
    let body = if body.is_empty() || body.ends_with('\n') {
        body
    } else {
        body + "\n"
    };
    frontmatter::join(head, &body, None)
}

/// Everything up to the first write: the refusals Python prints, and every reason to hand the call over, in
/// Python's order. The body is read last: every other reason to hand the call over is settled first.
fn prepare(call: &Call, folders: &Folders) -> Result<Plan, Outcome> {
    let Stored {
        claim,
        context,
        short,
    } = refusals(call)?;
    let target = match call.scope {
        Scope::Global => locate_global(call, folders)?,
        Scope::Project => locate_project(call, folders)?,
    };
    check_options(call)?;
    let checked = check_files(call, &target)?;
    let on = call.seen_on.unwrap_or(call.today);
    let Some((sources, log)) = stored_sources(call.sources, call.outcome, on) else {
        return defer("a session source with characters whose lower case may differ");
    };
    let mut fields = Fields {
        end: checked.end,
        sources,
        log,
        short,
        released: None,
        triage: None,
    };
    if transcript::is_from(call) {
        let edges = transcript::edge_entries(call, folders, &fields.sources)?;
        fields.sources.extend(edges);
        let standing =
            transcript::standing(call, target.scope, &fields.sources, &checked.lifetimes)?;
        fields.end = standing.end;
        fields.released = standing.released;
        fields.triage = standing.triage;
    }
    let head = render_head(call, &claim, context.as_deref(), &fields)?;
    let registry = match &target.project {
        Some(project) => plan_registry(call.env, project, call.today)?,
        None => None,
    };
    let body = read_body(checked.body_path)?;
    let slug = slug_of(&claim);
    let texts = Texts {
        claim: &claim,
        context: context.as_deref(),
        body: &body,
        sources: call.sources,
        slug: &slug,
        short: fields.short.as_deref(),
    };
    let screened = screen(
        call.env,
        &texts,
        call.kind,
        call.scope == Scope::Global,
        call.owner_approved,
    )?;
    transcript::check_sessions(call)?;
    Ok(Plan {
        target,
        claim,
        rendered: join(&head, body),
        registry,
        screened,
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
    done(String::new(), stderr, 3)
}

/// The usage line of a finished call.
fn log_remembered(call: &Call, scope: &str) {
    let mut entry = vec![
        ("cmd", Json::Str("remember".to_owned())),
        ("scope", Json::Str(scope.to_owned())),
    ];
    if call.owner_approved {
        entry.push(("owner_approved", Json::Bool(true)));
    }
    log_usage_line(call.store, &entry, call.env, call.cwd);
}

fn apply(call: &Call, plan: &Plan) -> Result<Outcome, Outcome> {
    let Target {
        scope,
        project,
        folder,
    } = &plan.target;
    let existing = load_memories(folder, *scope);
    if let Some(outcome) = deferral_by_records(call, plan, &existing) {
        return Ok(outcome);
    }
    let live: Vec<&Memory> = existing.iter().filter(|m| m.is_live(call.today)).collect();
    if !call.force {
        let same = same_claims(&live, &plan.claim);
        if !same.is_empty() {
            plan.screened.make_list()?;
            return Ok(duplicates(&same));
        }
    }
    let Some(found) = related(&readable(&live), &plan.claim) else {
        return defer("a count this port cannot order");
    };
    // the last reason to hand the call over is behind us: Python makes the list before it reads it
    plan.screened.make_list()?;
    let exclude = match project {
        Some(project) => plan_exclude(project, folder)?,
        None => Exclude::Nothing,
    };
    let exclude_failed = match exclude {
        Exclude::Nothing => false,
        Exclude::Failed => true,
        Exclude::Write(path, text) => !write_exclude(&path, &text),
    };
    let written =
        std::fs::create_dir_all(folder).and_then(|()| create(folder, &plan.claim, &plan.rendered));
    let (handle, path) = match written {
        Ok(done) => done,
        Err(error) => {
            return Ok(refused(
                &format!("mem: {}", files::io_error(folder, &error).text()),
                2,
            ));
        }
    };
    if let (Some(project), Some(_)) = (project, &plan.registry) {
        refresh_registry(call.env, project, call.today);
    }
    let mut stderr = String::new();
    if exclude_failed {
        stderr.push_str(
            "mem: could not add .memory/ to .git/info/exclude; the folder may appear in git status.\n",
        );
    }
    stderr.push_str(&related_lines(&found));
    log_remembered(
        call,
        if project.is_some() {
            "project"
        } else {
            "global"
        },
    );
    Ok(done(
        format!("m:{handle}\t{}\n", shown(&path, project.as_deref(), folder)),
        stderr,
        0,
    ))
}

/// Runs the command: every refusal and every reason to defer that reads no record is settled first, as Python
/// does before it takes the write lock, so such an answer never creates the lock file or its state folder; the
/// load, the duplicate check and the write run under the lock. Nothing is written when the answer is
/// [`Outcome::Defer`].
#[must_use]
pub fn run(call: &Call) -> Outcome {
    match settle(call) {
        Ok(plan) => deferral_before_lock(call, &plan)
            .unwrap_or_else(|| run_locked(call.env, || apply(call, &plan))),
        Err(outcome) => outcome,
    }
}

/// The reasons to defer that read the records, asked once before the lock so such a deferral leaves no lock file
/// or state folder behind; `apply` asks again under the lock, where another writer may have changed the folder.
fn deferral_before_lock(call: &Call, plan: &Plan) -> Option<Outcome> {
    let existing = load_memories(&plan.target.folder, plan.target.scope);
    deferral_by_records(call, plan, &existing)
}

/// A live memory with characters whose Unicode tables may differ, or, when no duplicate answers the call first,
/// a set of related memories this port cannot order.
fn deferral_by_records(call: &Call, plan: &Plan, existing: &[Memory]) -> Option<Outcome> {
    let live: Vec<&Memory> = existing.iter().filter(|m| m.is_live(call.today)).collect();
    let candidates = if transcript::from_session(call) {
        transcript::with_lapsed(existing, &live, call.today)
    } else {
        live.clone()
    };
    if candidates.iter().any(|m| {
        uncertain(&m.claim) || m.context.as_deref().is_some_and(uncertain) || uncertain(&m.body)
    }) {
        return Some(Outcome::Defer(
            "a memory with characters whose Unicode tables may differ".to_owned(),
        ));
    }
    if !call.force && !same_claims(&candidates, &plan.claim).is_empty() {
        // a claim a session shows again is counted as a sighting by Python
        return transcript::is_from(call).then(|| {
            Outcome::Defer("a claim a record from a transcript already holds".to_owned())
        });
    }
    related(&readable(&live), &plan.claim)
        .is_none()
        .then(|| Outcome::Defer("a count this port cannot order".to_owned()))
}

/// The values the parser of Python refuses before anything else runs, and the calls only Python answers: a
/// transcript origin (sessions and their standing), a global write while the settle flag may start a run.
fn parsed(call: &Call) -> Result<(), Outcome> {
    let dates = [call.until, call.seen_on];
    if !KINDS.contains(&call.kind)
        || call.reach.is_some_and(|reach| !REACHES.contains(&reach))
        || call.weight.is_some_and(|weight| !WEIGHTS.contains(&weight))
        || call.origin.is_some_and(|origin| !ORIGINS.contains(&origin))
        || call
            .outcome
            .is_some_and(|outcome| !OUTCOMES.contains(&outcome))
        || dates
            .iter()
            .flatten()
            .any(|date| strict_date(date).is_none())
    {
        return defer("a value the parser refuses");
    }
    if call.scope == Scope::Global && call.env.get(SETTLE_FLAG) == Some("1") {
        return defer("a global write that may start a settle run");
    }
    Ok(())
}

fn settle(call: &Call) -> Result<Plan, Outcome> {
    parsed(call)?;
    let Ok(folders) = Folders::new(call.env) else {
        return defer("a location Python resolves with side effects");
    };
    prepare(call, &folders)
}

#[cfg(test)]
mod tests;
