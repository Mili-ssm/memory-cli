//! `mem synthesis add` and `mem synthesis append` (`commands/synthesis.py` `_synthesis_part`, `_synthesis_add`,
//! `_synthesis_append`): a section added to a synthesis, or text added to the end of one.
//!
//! Native for the call that gives the reference and the text file (and the heading, for `add`). The steps: the
//! decisions (the reference, the text file, the scans of the texts, the plan in `section.rs`, the notes the text
//! cites in `sources.rs`, the curation log) come first; the writes follow in Python's order (the forbidden-terms
//! list when there was none, the log line holding the file as it was, the file), then the usage line. A text on
//! standard input is the caller's, already read and decoded as Python decodes it. Python takes no write lock and
//! touches no index for these commands.
//!
//! Every refusal of Python's for the call is answered here with its words and exit code, and nothing is written
//! (but the forbidden-terms list, which Python makes before it scans): no such synthesis, a text it cannot read, an
//! empty one or one that opens with a frontmatter fence, a secret or a forbidden term, a reference that does not fit
//! the command, and what the edit or the part's `Sources:` line refuses. What goes to Python before any write is
//! what this port cannot judge as Python does: a text with a lone carriage return, one
//! Python decodes differently or one it can only read; a file with a carriage return, an accent in a heading or
//! another it does not load (`section::parse`); a heading with an accent; code, a `%` escape or an accent beside a
//! reference in a part (`sources.rs`); a `##` line that Python does not take for a heading; a synthesis file that
//! cannot be read as UTF-8; a curation log Python cannot append to. Three more are Python refusals (exit 2, its
//! words) left deferred in `screen.rs`: no place for the forbidden-terms list (neither `XDG_CONFIG_HOME` nor `HOME`; not
//! ported, no command needs it yet), and a list that cannot be read or made (their message carries the operating
//! system's error text). `add` with the note options also writes the knowledge note that summarizes the section
//! (`new/section_note.rs`): every decision of the note is made before the section is written; a note that
//! `check` then finds problems in is removed and the synthesis and its log put back, as Python does. An empty `--body-file` name is an empty text, which the section checks refuse natively.

use super::FOLDER;
use super::covered::broken_reason;
use super::covered::topics_of;
use super::section::{self, Refused, cleaned};
use super::sources::{self, State, Target, note_origin};
use crate::config::Env;
use crate::files;
use crate::files::body::{Unread, body_text};
use crate::memories::{Outcome, Screened, done, log_text_before, screen_refusing, writable_store};
use crate::notes::new::{
    Held, NoteFields, Prepared, Section as NoteSection, prepare, reason, write_section_note,
};
use crate::platform::safe_io;
use crate::py;
use crate::usage::{self, Json};
use std::path::{Path, PathBuf};

const CURATION_LOG: &str = ".curation-log";
const NOTE_FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];
/// `document.LONG_SECTION_WORDS`.
const LONG_SECTION_WORDS: usize = 800;

/// The two commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Add,
    Append,
    Edit,
}

impl Verb {
    fn name(self) -> &'static str {
        match self {
            Verb::Add => "add",
            Verb::Append => "append",
            Verb::Edit => "edit",
        }
    }

    fn done_word(self) -> &'static str {
        match self {
            Verb::Add => "added",
            Verb::Append => "appended",
            Verb::Edit => "edited",
        }
    }
}

/// What the call asks: the command, the reference, the heading (`add`), the text file and the day.
pub struct PartRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub verb: Verb,
    pub target: &'a str,
    /// `--section`; `None` for `append`.
    pub heading: Option<&'a str>,
    pub body_file: &'a str,
    /// Reads standard input as Python does, for `body_file` `-`; `None` when the caller cannot vouch for the text.
    /// Called only once every decision that needs no body is made, and before any write.
    pub stdin: &'a dyn Fn() -> Option<String>,
    pub approved: bool,
    /// `edit --shrink` and `edit --drop-references`: the guards of `edit` they lift.
    pub lifted: Lifted,
    /// `add` with the note options: the section and the note that summarizes it, both or neither.
    pub note: Option<NoteRequest<'a>>,
    pub today: &'a str,
}

/// The five options of `add` that write the note (`--note-slug`, `--note-claim`, `--note-body-file`, `--confidence`,
/// `--level`) and `--origin`, which only chooses the note's origin.
pub struct NoteRequest<'a> {
    pub slug: &'a str,
    pub claim: &'a str,
    pub body_file: &'a str,
    pub confidence: &'a str,
    pub level: &'a str,
    pub origin: Option<&'a str>,
}

/// The guards of `edit` the caller lifted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lifted {
    pub shrink: bool,
    pub drop_references: bool,
}

/// `split_ref`: the synthesis handle and the section handle of `s:<h>` or `s:<h>#<section>`.
pub(super) fn split_ref(reference: &str) -> (&str, Option<&str>) {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    match name.split_once('#') {
        Some((handle, section)) => (handle, Some(section).filter(|s| !s.is_empty())),
        None => (name, None),
    }
}

/// The file a link of a part names, as `_target_problem` sees it (`target` is the file part, unquoted, whole: a `#`
/// in it came from `%23` and belongs to the name):
/// where it resolves and whether that is a note of the store. `None` for a target this port cannot resolve as Python does.
pub(super) fn target_of(root: &Path, target: &str) -> Option<Target> {
    if target.contains(['\\', '\0']) {
        return None;
    }
    let base = files::resolve(&root.join(FOLDER));
    let resolved = files::resolve(&base.join(target));
    let Ok(inside) = resolved.strip_prefix(files::resolve(root)) else {
        return Some(Target {
            path: resolved,
            state: State::Outside,
        });
    };
    let kind = inside
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str());
    let name = resolved.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let note = kind.is_some_and(|k| NOTE_FOLDERS.contains(&k))
        && name.len() > ".md".len()
        && name.as_bytes().ends_with(b".md") // exactly: `Path.suffix == ".md"`
        && files::is_file(&resolved);
    Some(Target {
        path: resolved,
        state: if note { State::Note } else { State::Missing },
    })
}

/// The file a link of a part names, when `_target_problem` finds none for it: an existing note of the store.
pub(super) fn note_path(root: &Path, target: &str) -> Option<PathBuf> {
    target_of(root, target)
        .filter(|found| found.state == State::Note)
        .map(|found| found.path)
}

/// `document.validate_section` for the parts of `root`, as the verdict an edit asks for.
pub(super) fn check_in(root: &Path) -> impl Fn(&str) -> Result<(), Refused> {
    move |text| sources::check(text, &|target| target_of(root, target))
}

/// The log, which must be absent or a regular file: Python's append fails otherwise and says it its own way.
pub(in crate::notes) fn log_is_usable(log: &Path) -> bool {
    match std::fs::symlink_metadata(log) {
        Ok(meta) => meta.is_file(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// A log that is a link is refused before any write, where Python writes the note and then fails on the log: a
/// store file is a plain file on every system (a link needs privileges on Windows and may point outside the store).
pub(in crate::notes) fn linked_log_refusal(log: &Path, code: i32) -> Option<Outcome> {
    let linked = std::fs::symlink_metadata(log).is_ok_and(|meta| meta.file_type().is_symlink());
    linked.then(|| {
        done(
            String::new(),
            format!(
                "mem: {}: the curation log is a link, not a plain file; replace it with a regular file first, nothing was written\n",
                log.display()
            ),
            code,
        )
    })
}

fn failed(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// `_long_note`: the warning for a section that grew past the limit, empty otherwise.
fn long_note(handle: &str, section: &str, file: &str) -> String {
    let Ok(doc) = section::parse(file) else {
        return String::new();
    };
    let words = doc
        .sections
        .iter()
        .find(|s| s.handle == section)
        .map(|s| py::word_count(&s.text));
    match words {
        Some(n) if n > LONG_SECTION_WORDS => format!(
            "mem: s:{handle}#{section} has {n} words: consider splitting it into two parts (mem synthesis add).\n"
        ),
        _ => String::new(),
    }
}

/// The side effects in Python's order: the log line holding the file as it was, then the file.
fn write(
    path: &Path,
    (handle, action): (&str, &str),
    (before, after): (&str, &str),
    now: &str,
) -> Result<(), Outcome> {
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    log_text_before(path, (handle, action), before, now)
        .map_err(|error| failed(&files::io_error(&log, &error).message))?;
    safe_io::replace_file(path, after.as_bytes(), None)
        .map_err(|error| failed(&files::io_error(path, &error).message))
}

/// The synthesis the reference names and, for `append`, the section: `Err` is Python's refusal.
fn named<'a>(
    call: &PartRequest<'a>,
    root: &Path,
) -> Result<(&'a str, Option<&'a str>, PathBuf), Outcome> {
    let (handle, section) = split_ref(call.target);
    let path = root.join(FOLDER).join(format!("{handle}.md"));
    if !super::plan::is_handle(handle) || !files::is_file(&path) {
        return Err(failed(&format!("no synthesis named {}", call.target)));
    }
    Ok((handle, section, path))
}

/// The refusal of a reference that does not fit the command (`_synthesis_add`, `_synthesis_section_of`).
fn fits<'a>(call: &PartRequest, section: Option<&'a str>) -> Result<Option<&'a str>, &'static str> {
    match (call.verb, section) {
        (Verb::Add, Some(_)) => Err("add takes s:<handle>, not a section"),
        (Verb::Append, None) => Err("append takes s:<handle>#<section handle>"),
        (Verb::Edit, None) => Err("edit takes s:<handle>#<section handle>"),
        _ => Ok(section),
    }
}

/// `_synthesis_text`: no text file named (`--body-file ""`) is an empty text, which the section checks then refuse.
fn text_of(call: &PartRequest) -> Result<String, Unread> {
    if call.body_file.is_empty() {
        Ok(String::new())
    } else {
        body_text(call.body_file, call.stdin)
    }
}

/// A refusal after the scans: Python made the forbidden-terms list before the scans read it, so the call does too.
fn refusal(screened: &Screened, message: &str) -> Outcome {
    match screened.make_list() {
        Ok(()) => failed(message),
        Err(outcome) => outcome,
    }
}

/// `_synthesis_note_texts`: the text of the note `add` also writes. `None` without note options.
fn note_text(call: &PartRequest) -> Result<Option<String>, Outcome> {
    let Some(note) = &call.note else {
        return Ok(None);
    };
    if note.body_file == "-" {
        // Python reads standard input a second time for the note and finds it empty.
        return Err(Outcome::unported("a note body on standard input"));
    }
    match body_text(note.body_file, call.stdin) {
        Ok(text) => Ok(Some(text)),
        Err(Unread::Refused(message)) => Err(failed(&message)),
        Err(Unread::Unjudged) => Err(Outcome::unported("a text Python reads differently")),
    }
}

/// `_synthesis_refused`: the secret scan over every text, the forbidden terms of the section (`synthesis`) and of the
/// note (`note`: Python made the list in the first scan, so a refusal of the second makes it too).
fn screened(
    call: &PartRequest,
    heading: &str,
    body: &str,
    note_body: Option<&str>,
) -> Result<Screened, Outcome> {
    let claim = call.note.as_ref().map_or("", |note| note.claim);
    let texts: Vec<&str> = [heading, body]
        .into_iter()
        .chain(note_body.map(|_| claim))
        .chain(note_body)
        .collect();
    let screened = screen_refusing(
        call.env,
        (&texts, &[heading, body]),
        "synthesis",
        true,
        call.approved,
    )?;
    if let (Some(note), Some(note_body)) = (&call.note, note_body)
        && let Err(outcome) = screen_refusing(
            call.env,
            (&[], &[note.claim, note_body, note.slug]),
            "note",
            true,
            call.approved,
        )
    {
        if matches!(outcome, Outcome::Done { .. }) {
            screened.make_list()?;
        }
        return Err(outcome);
    }
    Ok(screened)
}

/// The note `add` writes with its section, decided before anything is written; `None` without note options.
fn prepared_note(
    call: &PartRequest,
    (root, handle): (&Path, &str),
    file: &str,
    (edited, body, note_body): (&section::Edited, &str, Option<&str>),
) -> Result<Option<Prepared>, Held> {
    let (Some(note), Some(note_body)) = (&call.note, note_body) else {
        return Ok(None);
    };
    let text = cleaned(body);
    let held = |why: &'static str| Held::Outcome(Outcome::unported(why));
    let origin = match note.origin {
        Some(origin) => origin,
        None => {
            note_origin(&text).ok_or_else(|| held("a Sources line Python reads differently"))?
        }
    };
    let topics = topics_of(file).map_err(|_| held(section::UNREAD))?;
    let fields = NoteFields {
        slug: note.slug,
        claim: note.claim,
        confidence: note.confidence,
        level: note.level,
        origin,
    };
    let linked = NoteSection {
        part_of: format!("{handle}#{}", edited.handle),
        text: &text,
    };
    let today = call.today;
    prepare((root, today), &topics, (&fields, note_body), &linked).map(Some)
}

/// What `add` reads of the synthesis and its log before it writes, to put them back when the note fails.
struct Snapshot {
    path: PathBuf,
    before: Vec<u8>,
    log_before: Option<Vec<u8>>,
}

impl Snapshot {
    /// `synthesis_edit.snapshot`; `None` for a file or log that cannot be read.
    fn take(path: &Path) -> Option<Self> {
        let log = path.with_file_name(CURATION_LOG);
        let log_before = match std::fs::read(&log) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Self {
            path: path.to_owned(),
            before: std::fs::read(path).ok()?,
            log_before,
        })
    }

    /// `undo`: the synthesis and its log as they were. Both are attempted; `Err` names every file left changed.
    fn restore(&self) -> Result<(), String> {
        let log = self.path.with_file_name(CURATION_LOG);
        let mut left = Vec::new();
        let mut note = |result: std::io::Result<()>, path: &Path| {
            if let Err(error) = result {
                left.push(files::io_error(path, &error).message);
            }
        };
        note(
            safe_io::replace_file(&self.path, &self.before, None),
            &self.path,
        );
        match &self.log_before {
            None => match std::fs::remove_file(&log) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    note(Err(error), &log);
                }
                _ => {}
            },
            Some(bytes) => note(safe_io::replace_file(&log, bytes, None), &log),
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(left.join("; "))
        }
    }
}

/// The file with the edit the command asks for.
fn edited_file(
    call: &PartRequest,
    (root, handle, section): (&Path, &str, Option<&str>),
    (file, body): (&str, &str),
) -> Result<section::Edited, Refused> {
    let check = check_in(root);
    match (call.verb, section, call.heading) {
        (Verb::Add, _, Some(heading)) => section::add(file, (heading, body), call.today, &check),
        (Verb::Edit, Some(section), _) => section::edit(
            file,
            (handle, section, body),
            call.today,
            (&check, &|old, new| {
                super::guard::edit_guard(
                    old,
                    new,
                    (call.lifted.shrink, call.lifted.drop_references),
                )
            }),
        ),
        (_, Some(section), _) => section::append(file, (handle, section, body), call.today, &check),
        _ => Err(Refused::Unjudged(
            "a reference that does not fit the command",
        )),
    }
}

/// The writes: the log line and the file, then the note when there is one. A note that fails puts the synthesis and
/// its log back (`_add_with_note`). Returns the note's path.
fn write_all(
    root: &Path,
    path: &Path,
    (handle, action): (&str, &str),
    (before, after, now): (&str, &str, &str),
    prepared: Option<&Prepared>,
) -> Result<Option<String>, Outcome> {
    let Some(snapshot) = Snapshot::take(path) else {
        return Err(Outcome::unported("a synthesis or log Python cannot read"));
    };
    write(path, (handle, action), (before, after), now)?;
    let Some(prepared) = prepared else {
        return Ok(None);
    };
    write_section_note(root, prepared)
        .map(Some)
        .map_err(|outcome| after_failed_note(&snapshot, outcome))
}

/// The answer once the note failed: the synthesis and its log are put back first. A hand-over is only safe after
/// a rollback that worked (Python would add the section a second time); one that failed is a failure naming what
/// was left changed.
fn after_failed_note(snapshot: &Snapshot, outcome: Outcome) -> Outcome {
    match snapshot.restore() {
        Ok(()) => outcome,
        Err(left) => failed(&format!(
            "{}; the synthesis could not be put back: {left}",
            reason(&outcome)
        )),
    }
}

/// Runs `mem synthesis add` or `append`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn write_part(call: &PartRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let (handle, section, path) = match named(call, root) {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    let body = match text_of(call) {
        Ok(body) => body,
        Err(Unread::Refused(message)) => return failed(&message),
        Err(Unread::Unjudged) => {
            return Outcome::unported("a text Python reads differently");
        }
    };
    let note_body = match note_text(call) {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let heading = call.heading.unwrap_or("");
    let screened = match screened(call, heading, &body, note_body.as_deref()) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let section = match fits(call, section) {
        Ok(section) => section,
        Err(message) => return refusal(&screened, message),
    };
    let Some(file) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Outcome::unported("a synthesis that cannot be read");
    };
    let edited = edited_file(call, (root, handle, section), (&file, &body));
    let edited = match edited {
        Ok(edited) => edited,
        Err(Refused::Unjudged(section::UNREAD)) => match broken_reason(&file) {
            // `load_one` records the error and the command words it with the file's name
            Ok(Some(reason)) => return refusal(&screened, &format!("{handle}.md: {reason}")),
            _ => return Outcome::unported(section::UNREAD),
        },
        Err(Refused::Message(message)) => return refusal(&screened, &message),
        Err(Refused::Crash(message)) => return failed(message),
        Err(Refused::Unjudged(why)) => return Outcome::unported(why),
    };
    let prepared = match prepared_note(
        call,
        (root, handle),
        &file,
        (&edited, &body, note_body.as_deref()),
    ) {
        Ok(prepared) => prepared,
        Err(Held::Refused(message)) => return refusal(&screened, &message),
        Err(Held::Outcome(outcome)) => return outcome,
    };
    if let Some(refusal) = linked_log_refusal(&path.with_file_name(CURATION_LOG), 1) {
        return refusal;
    }
    if !log_is_usable(&path.with_file_name(CURATION_LOG)) {
        return Outcome::unported("a curation log Python cannot append to");
    }
    if let Err(outcome) = screened.make_list() {
        return outcome;
    }
    let now = usage::utc_stamp(call.env);
    let action = call.verb.name();
    let note_rel = match write_all(
        root,
        &path,
        (handle, action),
        (&file, &edited.text, &now),
        prepared.as_ref(),
    ) {
        Ok(rel) => rel,
        Err(outcome) => return outcome,
    };
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("synthesis".to_owned())),
            ("action", Json::Str(action.to_owned())),
        ],
        call.env,
        &now,
        call.cwd,
    );
    done(
        format!(
            "s:{handle}#{}\t{}\n{}",
            edited.handle,
            call.verb.done_word(),
            note_rel.map_or_else(String::new, |rel| format!("{rel}\n"))
        ),
        long_note(handle, &edited.handle, &edited.text),
        0,
    )
}

#[cfg(test)]
mod tests;
