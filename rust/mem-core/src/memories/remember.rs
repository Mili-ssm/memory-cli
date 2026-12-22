//! `mem remember` for a project or the global scope (`commands/memory/remember.py::_remember`,
//! `memories/write.py::write_memory`; what a transcript origin adds is in `transcript.rs`): write a new memory in the folder, say where, and name the
//! memories that look like it.
//!
//! The command runs in Python's order under the write lock: the refusals that print, the load, the identical-claim
//! check, the `.git/info/exclude` line (project), the forbidden-terms list when it is missing (global), the one new
//! file, the registry refresh (project), the usage line. A call this port cannot answer the way Python does (a
//! claim a record from a transcript already holds, a text a scan refuses or cannot vouch for, a settings file whose problem only Python can word) is decided before the
//! first write and returns [`Outcome::Defer`] with the lock released. Every choice is made before the body file is
//! read, and a body file that is not a regular file (standard input, a FIFO) defers up front, because Python
//! could not read it again.
//!
//! A project the store links by its remote is written in its linked folder; the registry write Python makes while it
//! finds the link (`Resolved::record`) is made once the call is past its last reason to hand over, and a refusal that
//! follows the resolution is handed over, so the registry is written by one side only.
//!
//! A typed project call (no origin) that the owner's `link-remotes` file consents to link runs the native `mem
//! projects link` first (`link.rs`), decided before any write. The link is the one write a deferral may follow:
//! the lines it prints go back to the caller in [`Remembered::announced`], to be printed before the answer or the
//! hand-over (the contract is on that type). One situation defers more than it looks: one live memory in the folder with text outside
//! the `STABLE` allowlist of `text.rs` defers every write in that folder.

mod again;
mod fields;
mod link;
mod screen;
mod text;
mod transcript;

use super::command::end::{End, EndFlags, end_choice, span_parses};
use super::command::exclude::{self, Exclude};
use super::command::lifetimes::{Lifetimes, load_for};
use super::command::screen::Screened;
use super::command::{
    Outcome, READ_ONLY_MEMORIES, asks_settle_check, defer_byte_exact, defer_shape, defer_unported,
    done, in_read_only_store, log_usage_line, plan_registry, read_only_refusal, refresh_registry,
    refuse_unreachable, run_locked, strict_date,
};
use super::locations::Resolved;
use super::model::{ascii_short_problems, short_refusal};
use super::{
    Memory, ORIGINS, REACHES, Scope, WEIGHTS, load_memories, quarantined, valid_short, valid_topic,
};
use crate::config::Env;
use crate::files;
use crate::frontmatter;
use crate::memories::KINDS;
use crate::memories::locations::register;
use crate::memories::search::Folders;
use crate::memories::sightings::{Place, edge_entries};
use crate::py::{line_count, squash, universal_newlines};
use crate::usage::Json;
use crate::yaml::{self, Layout, Value};
use fields::stored_sources;
use screen::{Texts, screen};
use std::fmt::Write as _;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use text::{readable, related};

pub use text::{may_hold_secret, same_claim, slug_of, uncertain, words};

const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];
const SHORT_LIMIT: usize = 120;

/// What the command is asked: the options as typed.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch per option of the command line"
)]
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1` (`platform::sandbox::active`): the project's own `.memory/` only, no registry write.
    pub sandboxed: bool,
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
    /// `--body-file`: a path, or `-` for standard input.
    pub body_file: Option<&'a str>,
    /// Reads standard input as Python does, for a body file `-`; `None` when the caller cannot vouch for the text.
    pub stdin: &'a dyn Fn() -> Option<String>,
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
    /// `--until`: a date as typed.
    pub until: Option<&'a str>,
    /// `--valid-until`: a date as typed.
    pub valid_until: Option<&'a str>,
    /// `--for`: `<N>d`, `none` or `default` as typed.
    pub span: Option<&'a str>,
}

impl<'a> Call<'a> {
    fn end_flags(&self) -> EndFlags<'a> {
        EndFlags {
            until: self.until,
            valid_until: self.valid_until,
            span: self.span,
        }
    }
}

fn refused(message: &str, code: i32) -> Outcome {
    done(String::new(), format!("{message}\n"), code)
}

/// The body file as a path to read later (`-` stays: standard input, kept by the caller for Python after a
/// deferral). Only a regular file can be read again by Python after a deferral: a FIFO, a device or `/dev/fd/*`
/// would reach it empty, so they defer before any read.
fn body_path_of(path: Option<&str>) -> Result<Option<&str>, Outcome> {
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    if path == "-" {
        return Ok(Some(path));
    }
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return defer_unported("a body file that is not a regular file");
    }
    Ok(Some(path))
}

/// The text of `--body-file` as `common._memory_body` reads it: universal newlines. A file this port cannot read
/// as Python does goes to Python.
fn read_body(path: Option<&str>, stdin: &dyn Fn() -> Option<String>) -> Result<String, Outcome> {
    let Some(path) = path else {
        return Ok(String::new());
    };
    if path == "-" {
        return stdin().map_or_else(
            || defer_unported("a standard input Python reads differently or this port cannot read"),
            Ok,
        );
    }
    let Ok(bytes) = std::fs::read(path) else {
        return defer_unported("a body that cannot be read");
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer_unported("a body that is not UTF-8");
    };
    Ok(universal_newlines(&text))
}

/// What the options settle for the new file besides the claim.
struct Fields {
    /// The end date chosen by hand or the lifetime of its kind, and the mark.
    end: End,
    sources: Vec<String>,
    log: Vec<String>,
    short: Option<String>,
    /// The release date and triage a record from a transcript gets from its standing.
    released: Option<String>,
    triage: Option<&'static str>,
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
    put("valid_until_set", some(fields.end.mark));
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
    /// The registry write Python makes while it finds the linked folder by remote, made before the call asks for the write lock.
    resolved: Option<Resolved>,
}

impl Target {
    fn records(&self) -> bool {
        self.resolved.as_ref().is_some_and(Resolved::records)
    }

    fn record(&self, call: &Call) {
        if let Some(resolved) = &self.resolved {
            resolved.record(call.env, call.today);
        }
    }
}

struct Plan {
    target: Target,
    claim: String,
    rendered: String,
    registry: Option<register::Planned>,
    screened: Screened,
    end_refusal: Option<Outcome>,
    lifetimes: Lifetimes,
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
        return defer_unported("a claim with characters whose Unicode tables may differ");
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
    {
        match ascii_short_problems(&claim, short) {
            None => return defer_unported("a short form with characters outside ASCII"),
            Some(reasons) if !reasons.is_empty() => {
                return Err(refused(&format!("mem: {}", short_refusal(&reasons)), 2));
            }
            Some(_) => {}
        }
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
        return defer_unported("no project Python resolves without side effects");
    };
    let resolved = match folders.resolved_or_stop(&project) {
        Ok(Ok(resolved)) => resolved,
        Ok(Err(message)) => return Err(refuse_unreachable(&message)),
        Err(shape) => return defer_shape(shape),
    };
    let folder = resolved.folder.clone();
    if in_read_only_store(call.store, &[&project, &folder]) {
        return Err(read_only_refusal(Scope::Project));
    }
    Ok(Target {
        scope: Scope::Project,
        project: Some(project),
        folder,
        resolved: Some(resolved),
    })
}

/// The global folder, refused as Python refuses when there is none or it lies in a read-only store.
fn locate_global(call: &Call, folders: &Folders) -> Result<Target, Outcome> {
    let Ok(root) = folders.memories_root(call.store) else {
        return defer_unported("a global folder Python resolves differently");
    };
    let Some(folder) = root else {
        return Err(refused(
            "mem: no folder for global memories: set the plugin's \"memories\" option, or MEM_MEMORIES, or use a store made with \"mem init\".",
            2,
        ));
    };
    if in_read_only_store(call.store, &[&folder]) {
        return Err(refused(READ_ONLY_MEMORIES, 2));
    }
    Ok(Target {
        scope: Scope::Global,
        project: None,
        folder,
        resolved: None,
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
    /// Python's refusal of two end flags, answered after the link (`_remember_check_end` follows `auto_link`).
    end_refusal: Option<Outcome>,
    lifetimes: Lifetimes,
}

/// The reasons to hand the call over that need a read: the body file, the settings, the folder.
fn check_files<'a>(call: &Call<'a>, target: &Target) -> Result<Checked<'a>, Outcome> {
    let body_path = body_path_of(call.body_file)?;
    let project_folder = target.project.is_some().then_some(target.folder.as_path());
    let Some(lifetimes) = load_for(call.env, call.store, project_folder, target.scope) else {
        return defer_unported("a settings problem only Python can word");
    };
    let (end, end_refusal) = match end_choice(call.end_flags(), call.kind, call.today, &lifetimes) {
        Ok(end) => (end, None),
        Err(refusal @ Outcome::Done { .. }) => (End::not_chosen(), Some(refusal)),
        Err(deferral) => return Err(deferral),
    };
    // no flag: the end is the lifetime of the kind, with no mark (`write_memory` computes it)
    let end = if end.chosen || end_refusal.is_some() {
        end
    } else {
        End {
            date: lifetimes.end(call.kind, call.today)?,
            ..end
        }
    };
    if files::is_link(&target.folder) || (target.folder.exists() && !target.folder.is_dir()) {
        return defer_unported("a memory folder Python refuses or cannot create");
    }
    Ok(Checked {
        body_path,
        end,
        end_refusal,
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
        .or_else(|_| defer_unported("a record whose YAML this port does not write"))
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
    let stored = refusals(call)?;
    let target = match call.scope {
        Scope::Global => locate_global(call, folders)?,
        Scope::Project => locate_project(call, folders)?,
    };
    let recording = target.records();
    // Python records a link it found by remote before it goes on, and its refusals after that point stand beside the
    // write: this port hands them over, so the registry is written by one side only
    plan_after_locating(call, folders, stored, target).map_err(|answer| {
        if recording && !matches!(answer, Outcome::Defer(_)) {
            Outcome::unported("a refusal after a link found by remote, which Python records")
        } else {
            answer
        }
    })
}

fn plan_after_locating(
    call: &Call,
    folders: &Folders,
    stored: Stored,
    target: Target,
) -> Result<Plan, Outcome> {
    let Stored {
        claim,
        context,
        short,
    } = stored;
    check_options(call)?;
    let checked = check_files(call, &target)?;
    let on = call.seen_on.unwrap_or(call.today);
    let Some((sources, log)) = stored_sources(call.sources, call.outcome, on) else {
        return defer_unported("a session source with characters whose lower case may differ");
    };
    let mut fields = Fields {
        end: checked.end,
        sources,
        log,
        short,
        released: None,
        triage: None,
    };
    let mut end_refusal = checked.end_refusal;
    if transcript::is_from(call) {
        let place = Place {
            env: call.env,
            sandboxed: call.sandboxed,
            cwd: call.cwd,
        };
        let chosen = fields.end.chosen;
        if chosen && end_refusal.is_none() {
            end_refusal =
                transcript::end_refusal(call, target.scope, &fields.sources, &checked.lifetimes)?;
        }
        let edges = edge_entries(&place, folders, &fields.sources)?;
        fields.sources.extend(edges);
        let standing = transcript::standing(
            call,
            target.scope,
            &fields.sources,
            (&checked.lifetimes, chosen),
        )?;
        if let Some(end) = standing.end {
            fields.end = end;
        }
        fields.released = standing.released;
        fields.triage = standing.triage;
    }
    let head = render_head(call, &claim, context.as_deref(), &fields)?;
    // a sandboxed session writes no registry (`shared.register_project`)
    let registry = match &target.project {
        Some(project) if !call.sandboxed => plan_registry(call.env, project, call.today)?,
        _ => None,
    };
    let body = read_body(checked.body_path, call.stdin)?;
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
        end_refusal,
        lifetimes: checked.lifetimes,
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

fn apply(call: &Call, plan: &Plan, settle_check: &mut bool) -> Result<Outcome, Outcome> {
    let Target {
        scope,
        project,
        folder,
        ..
    } = &plan.target;
    let existing = load_memories(folder, *scope);
    if let Some(outcome) = deferral_by_records(call, plan, &existing) {
        return Ok(outcome);
    }
    let live: Vec<&Memory> = existing.iter().filter(|m| m.is_live(call.today)).collect();
    if !call.force {
        let same = same_claims(&candidates_of(call, &existing, &live), &plan.claim);
        if !same.is_empty() {
            plan.screened.make_list()?;
            return Ok(shown_again(call, plan, &same));
        }
    }
    let Some(found) = related(&readable(&live), &plan.claim) else {
        return defer_unported("a count this port cannot order");
    };
    // the last reason to hand the call over is behind us: Python makes the list before it reads it
    plan.screened.make_list()?;
    let exclude = match project {
        Some(project) if folder.parent() == Some(project) => exclude::plan(project)?,
        _ => Exclude::Nothing,
    };
    let exclude_failed = match exclude {
        Exclude::Nothing => false,
        Exclude::Failed => true,
        Exclude::Write(path, text) => !exclude::write(&path, &text),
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
    // a record written into quarantine asks for no settle run
    *settle_check = asks_settle_check(call.env, *scope, call.origin)
        && !load_memories(folder, *scope)
            .iter()
            .any(|m| m.handle == handle && quarantined(m));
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

/// What `mem remember` answers: the outcome, and the lines Python printed before it reached that outcome.
///
/// `announced` is the notice of an automatic link and the linker's own notices. They are NOT part of the outcome:
/// the caller prints them on standard error first, whatever the outcome is. For a [`Outcome::Done`] they come
/// before its own standard error, where Python prints them. For an [`Outcome::Defer`] after the project was
/// linked they must still be printed before the hand-over, because Python then finds the project linked and prints
/// nothing about it. A deferral before the link, or after a notice that the store holds the folder already, has
/// `announced` empty: Python prints those lines itself.
#[derive(Debug, PartialEq, Eq)]
pub struct Remembered {
    pub outcome: Outcome,
    pub announced: String,
    /// The write was made and asks for a settle check (`asks_settle_check`, and the record is not quarantined).
    pub settle_check: bool,
}

impl Remembered {
    fn plain(outcome: Outcome) -> Self {
        Self {
            outcome,
            announced: String::new(),
            settle_check: false,
        }
    }
}

/// The lines of the link step and whether the link was written.
struct Linking {
    lines: String,
    written: bool,
}

/// Runs the command: every refusal and every reason to defer that reads no record is settled first, as Python
/// does before it takes the write lock, so such an answer never creates the lock file or its state folder; the
/// load, the duplicate check and the write run under the lock. Nothing is written when the answer is
/// [`Outcome::Defer`] before the link; a link already written stays (Python continues in the linked folder), and
/// its lines are in [`Remembered::announced`].
#[must_use]
pub fn run(call: &Call) -> Remembered {
    let first = match settle(call) {
        Ok(plan) => plan,
        Err(outcome) => return Remembered::plain(outcome),
    };
    // the records of the folder are what the linked folder will hold: any hand-over for them comes before the link
    if let Some(outcome) = deferral_before_lock(call, &first) {
        return Remembered::plain(outcome);
    }
    let mut settle_check = false;
    let (mut plan, linking) = match link::decide(call, &first.target) {
        Err(outcome) => return Remembered::plain(outcome),
        Ok(link::Decision::Stay) => (first, no_link(String::new())),
        Ok(link::Decision::Notice(notice)) => (first, no_link(notice)),
        Ok(link::Decision::Link(slug)) => match linked(call, first, &slug) {
            Ok(done) => done,
            Err(answer) => return answer,
        },
    };
    // Python refuses two end flags after the link and before the lock, once its term check made the global list
    // what Python prints about the settings (`lifetimes_for`) comes right after that term check
    let outcome = match plan.end_refusal.take() {
        Some(_) if plan.target.records() => {
            Outcome::unported("a refusal after a link found by remote, which Python records")
        }
        Some(refusal) => plan
            .screened
            .make_list()
            .map_or_else(|deferral| deferral, |()| plan.lifetimes.announced(refusal)),
        None => deferral_before_lock(call, &plan).unwrap_or_else(|| {
            // Python records the link while it resolves the folder, before it asks for the lock: a busy lock
            // leaves the registry written
            plan.target.record(call);
            plan.lifetimes.announced(run_locked(call.env, || {
                apply(call, &plan, &mut settle_check)
            }))
        }),
    };
    // a notice that the store holds the folder is Python's to print again when it takes the call over
    let announced = if matches!(outcome, Outcome::Defer(_)) && !linking.written {
        String::new()
    } else {
        linking.lines
    };
    Remembered {
        outcome,
        announced,
        settle_check,
    }
}

fn no_link(lines: String) -> Linking {
    Linking {
        lines,
        written: false,
    }
}

/// Links the project and answers the plan for the folder it now has, with the lines the link prints; the plan it
/// had when the linker refuses (Python keeps writing in `.memory/`). `Err` is the answer of a call that ends after
/// the link was written: it carries the lines too.
fn linked(call: &Call, first: Plan, slug: &str) -> Result<(Plan, Linking), Remembered> {
    let notices = match link::carry_out(call, call.cwd) {
        Ok(Some(notices)) => notices,
        Ok(None) => return Ok((first, no_link(String::new()))),
        Err(outcome) => return Err(Remembered::plain(outcome)),
    };
    let lines = link::announced(slug) + &notices;
    match settle(call) {
        Ok(plan) => Ok((
            plan,
            Linking {
                lines,
                written: true,
            },
        )),
        Err(outcome) => Err(Remembered {
            outcome,
            announced: lines,
            settle_check: false,
        }),
    }
}

/// The reasons to defer that read the records, asked once before the lock so such a deferral leaves no lock file
/// or state folder behind; `apply` asks again under the lock, where another writer may have changed the folder.
fn deferral_before_lock(call: &Call, plan: &Plan) -> Option<Outcome> {
    let existing = load_memories(&plan.target.folder, plan.target.scope);
    deferral_by_records(call, plan, &existing)
}

/// The memories a claim is compared with: the live ones and, for a call from a session, the lapsed ones from a
/// transcript.
fn candidates_of<'a>(call: &Call, existing: &'a [Memory], live: &[&'a Memory]) -> Vec<&'a Memory> {
    if transcript::from_session(call) {
        transcript::with_lapsed(existing, live, call.today)
    } else {
        live.to_vec()
    }
}

/// What a claim held already is answered with: the session onto the record, or the duplicate refusal.
fn again_plan(call: &Call, plan: &Plan, same: &[&Memory]) -> Result<Option<again::Again>, Outcome> {
    let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
        return defer_unported("a location Python resolves with side effects");
    };
    again::plan(call, &plan.lifetimes, &folders, same)
}

fn shown_again(call: &Call, plan: &Plan, same: &[&Memory]) -> Outcome {
    match again_plan(call, plan, same) {
        Ok(Some(again)) => again.carry_out(call),
        Ok(None) => duplicates(same),
        Err(deferral) => deferral,
    }
}

/// A live memory with characters whose Unicode tables may differ, or, when no duplicate answers the call first,
/// a set of related memories this port cannot order.
fn deferral_by_records(call: &Call, plan: &Plan, existing: &[Memory]) -> Option<Outcome> {
    let live: Vec<&Memory> = existing.iter().filter(|m| m.is_live(call.today)).collect();
    let candidates = candidates_of(call, existing, &live);
    if candidates.iter().any(|m| {
        uncertain(&m.claim) || m.context.as_deref().is_some_and(uncertain) || uncertain(&m.body)
    }) {
        return Some(Outcome::unported(
            "a memory with characters whose Unicode tables may differ",
        ));
    }
    if !call.force {
        let same = same_claims(&candidates, &plan.claim);
        if !same.is_empty() {
            // the answer is the duplicate refusal or the sighting; only a deferral is wanted here
            return again_plan(call, plan, &same).err();
        }
    }
    if related(&readable(&live), &plan.claim).is_none() {
        return Some(Outcome::unported("a count this port cannot order"));
    }
    None
}

/// The values the parser of Python refuses before anything else runs (the binary answers the refusal from its option
/// table), and the calls only Python answers: a
/// transcript origin (sessions and their standing).
fn parsed(call: &Call) -> Result<(), Outcome> {
    let dates = [call.until, call.valid_until, call.seen_on];
    if !KINDS.contains(&call.kind)
        || call.reach.is_some_and(|reach| !REACHES.contains(&reach))
        || call.weight.is_some_and(|weight| !WEIGHTS.contains(&weight))
        || call.origin.is_some_and(|origin| !ORIGINS.contains(&origin))
        || call.span.is_some_and(|span| !span_parses(span))
        || call
            .outcome
            .is_some_and(|outcome| !OUTCOMES.contains(&outcome))
        || dates
            .iter()
            .flatten()
            .any(|date| strict_date(date).is_none())
    {
        return defer_byte_exact("a value the parser refuses");
    }
    Ok(())
}

fn settle(call: &Call) -> Result<Plan, Outcome> {
    parsed(call)?;
    let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
        return defer_unported("a location Python resolves with side effects");
    };
    prepare(call, &folders)
}

#[cfg(test)]
mod tests;
