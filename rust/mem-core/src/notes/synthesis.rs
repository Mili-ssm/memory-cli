//! `mem synthesis new` (`commands/synthesis.py` `_synthesis_create`): the file of a synthesis with its summary.
//!
//! Native for the call that gives the title, the topics and the slug, in Python's order: the topics (`plan.rs`,
//! with the topics the other syntheses cover in `covered.rs`), the summary from `--summary-file` (a file or standard
//! input, read as `add` reads its text), the scans of the texts, the slug and the plan, then the writes (the
//! forbidden-terms list when there was none, the folder, the file) and the usage line. Every refusal of Python's
//! for the call is answered here with its words and exit code (1, or 4 and 5 from the scans), and nothing is
//! written but the forbidden-terms list, which Python makes before it scans. Python takes no write lock and
//! touches no index for this command.
//!
//! Left to Python before any write, for what this port cannot judge as Python does: a summary on standard input
//! Python decodes differently or one it can only read; a synthesis in the store that Python loads with an error it
//! does not tell for certain (a YAML error, a heading with an accent, a carriage return, bytes that are not
//! UTF-8; the others it skips as Python does); a `topics.yaml` Python words itself; a title or topic with a
//! control character (Python dumps it escaped); no place for the forbidden-terms list, or one that cannot be read.
//!
//! `add` and `append` (a section added, text added to one) are in `part.rs`, with the edits of the file in
//! `section.rs`, the part Python accepts in `sources.rs` and the headings of a file in `headings.rs`. What
//! `mem check` needs (the syntheses that load, whether a part has a problem) is in `verdict.rs`.

mod change;
mod code;
mod conserve;
pub(super) mod covered;
mod detach;
mod findings;
pub(super) mod guard;
mod headings;
mod join;
mod library;
mod link;
mod listing;
mod logged;
pub(super) mod plan;
pub(super) mod reference;
mod references;
mod refs;
mod retopic;
mod safe_attach;
pub(super) mod section;
mod shown;
pub(super) mod sources;
mod structure;
mod units;
mod verdict;

pub(in crate::notes) use self::change::Added;
pub(in crate::notes) use self::conserve::{missing, supports, with_see_also};
pub use self::covered::Unjudged;
pub(crate) use self::covered::{broken_reason, frontmatter_refused};
pub use self::detach::{DetachRequest, detach_note};
pub(in crate::notes) use self::findings::{Superseded, section_messages};
pub(in crate::notes) use self::guard::plain_shrink;
pub(crate) use self::headings::{handle_of, headings};
pub(in crate::notes) use self::join::{
    append_claim, apply_part_text, is_accepted, is_listed, set_part_of, with_reference,
    with_section,
};
pub use self::library::{Library, SectionHit};
pub use self::link::{AttachRequest, attach_note};
pub(in crate::notes) use self::link::{Unlinked, section_ref};
pub use self::listing::list_syntheses;
pub(in crate::notes) use self::reference::{linked_log_refusal, log_is_usable};
pub(crate) use self::references::{Found, RefSpan, is_ref, parse as parse_body, unquoted_file};
pub use self::refs::{RefsRequest, change_refs};
pub use self::retopic::{TopicsRequest, replace_topics};
pub use self::safe_attach::judge_attach;
pub(in crate::notes) use self::section::bumped;
pub(crate) use self::section::sources_line;
pub(in crate::notes) use self::shown::shown_file;
pub(crate) use self::sources::{is_relative, links};
pub use self::structure::{Action as SectionAction, SectionRequest, restructure_section};
pub(in crate::notes) use self::units::{fingerprint, is_current, note_fingerprint, unit_texts};
pub(crate) use self::units::{short_digest, without_references};
pub(in crate::notes) use self::verdict::{
    Entry, Loaded, Part as Section, entries, is_summary, load, load_one, topics_of_broken,
};

use self::covered::covered_by;
use self::plan::{Options, Plan, Stop, checked_topics, plan};
pub(in crate::notes) use self::plan::{is_handle, render};
use super::topics::{Topics, TopicsError};
use crate::config::Env;
use crate::files;
pub(in crate::notes) use crate::files::body::{Unread, body_text};
use crate::memories::{Outcome, Screened, done, screen_refusing, writable_store};
use crate::usage::{self, Json};
use std::io::Write;
use std::path::Path;

pub(super) const FOLDER: &str = "syntheses";

/// What the call asks: the three options and the day.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub title: &'a str,
    pub topics: &'a str,
    pub slug: &'a str,
    /// `--summary-file`; `None` for an empty summary.
    pub summary_file: Option<&'a str>,
    /// Reads standard input as `PartRequest::stdin` does, for a summary file `-`.
    pub stdin: &'a dyn Fn() -> Option<String>,
    pub approved: bool,
    pub today: &'a str,
}

/// The refusal of a `topics.yaml` that cannot be listed.
const UNUSABLE_TOPICS: &str =
    "topics.yaml cannot be used: it is not valid YAML or holds a topic id that is not text";
const UNREADABLE_SYNTHESES: &str = "a file in syntheses/ cannot be read; run mem check";

/// An answer of Python's: its message on standard error and exit code 1 (`cmd_synthesis`).
fn failed(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// `_synthesis_new_topics`: the topics of the call, or the refusal.
fn topics_of<'a>(call: &Request<'a>, root: &Path) -> Result<Vec<&'a str>, Outcome> {
    let known = match Topics::load(root) {
        Ok(known) => known,
        Err(TopicsError::Message(message)) => return Err(failed(&message)),
        Err(TopicsError::Unsupported) => return Err(failed(UNUSABLE_TOPICS)),
    };
    let covered = covered_by(&root.join(FOLDER)).map_err(|_| failed(UNREADABLE_SYNTHESES))?;
    checked_topics(call.topics, &known, &covered).map_err(|message| failed(&message))
}

/// `_synthesis_text`: the summary, empty without `--summary-file`.
fn summary_of(call: &Request) -> Result<String, Outcome> {
    match call.summary_file {
        None | Some("") => Ok(String::new()),
        Some(source) => body_text(source, call.stdin).map_err(|why| match why {
            Unread::Refused(message) => failed(&message),
            Unread::Unjudged => {
                failed("cannot read the summary from standard input: it is not UTF-8 text")
            }
        }),
    }
}

/// A refusal after the scans: Python made the forbidden-terms list before the scans read it, so the call does too.
fn refusal(screened: &Screened, message: &str) -> Outcome {
    match screened.make_list() {
        Ok(()) => failed(message),
        Err(outcome) => outcome,
    }
}

/// The side effects in Python's order: the folder, then the file, never over another.
fn write(root: &Path, planned: &Plan) -> Result<(), Outcome> {
    let target = root.join(&planned.rel);
    let folder = target.parent().unwrap_or(root);
    if let Err(error) = std::fs::create_dir_all(folder) {
        // Python's `Path.mkdir` fails with a Win32 error on Windows (`[WinError N]`), unlike `open` below.
        let error = if cfg!(windows) {
            files::Win32Error::wrap(error)
        } else {
            error
        };
        return Err(failed(&files::io_error(folder, &error).message));
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    match options
        .open(&target)
        .and_then(|mut file| file.write_all(planned.text.as_bytes()))
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(failed(&format!("{} already exists", planned.rel)))
        }
        Err(error) => Err(failed(&files::io_error(&target, &error).message)),
    }
}

/// Runs `mem synthesis new`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn new_synthesis(call: &Request) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let listed = match topics_of(call, root) {
        Ok(listed) => listed,
        Err(outcome) => return outcome,
    };
    let summary = match summary_of(call) {
        Ok(summary) => summary,
        Err(outcome) => return outcome,
    };
    // Python scans the title and the summary for a secret, the title, slug and summary for a forbidden term.
    let screened = match screen_refusing(
        call.env,
        (&[call.title, &summary], &[call.title, call.slug, &summary]),
        "synthesis",
        true,
        call.approved,
    ) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let options = Options {
        title: call.title,
        slug: call.slug,
        summary: &summary,
        today: call.today,
    };
    let planned = match plan(&options, &listed) {
        Ok(planned) => planned,
        Err(Stop::Refused(message)) => return refusal(&screened, &message),
        Err(Stop::Unjudged(why)) => return failed(why),
    };
    if let Err(outcome) = screened.make_list() {
        return outcome;
    }
    if let Err(outcome) = write(root, &planned) {
        return outcome;
    }
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("synthesis".to_owned())),
            ("action", Json::Str("new".to_owned())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    done(
        format!("s:{}\t{}\n", planned.slug, planned.rel),
        String::new(),
        0,
    )
}
