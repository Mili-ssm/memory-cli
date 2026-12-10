//! `mem synthesis new` (`commands/synthesis.py` `_synthesis_create`): the file of a synthesis with an empty summary.
//!
//! Native for the call that gives the title, the topics and the slug. The steps: the decisions (the scans of the
//! texts, the plan in `plan.rs`, the topics the other syntheses cover in `covered.rs`, the path) come first and
//! any of them can hand the call to Python; the writes follow in Python's order (the forbidden-terms list when
//! there was none, the folder, the file), then the usage line. The summary comes from `--summary-file` (a file or
//! standard input, read as `add` reads its text); every refusal of Python's goes to Python. Python takes no write lock and touches no index for this command.
//!
//! `add` and `append` (a section added, text added to one) are in `part.rs`, with the edits of the file in
//! `section.rs`, the part Python accepts in `sources.rs` and the headings of a file in `headings.rs`. What
//! `mem check` needs (the syntheses that load, whether a part has a problem) is in `verdict.rs`.

mod change;
mod conserve;
mod covered;
mod headings;
mod join;
mod library;
mod link;
mod part;
mod plan;
mod references;
mod section;
mod sources;
mod units;
mod verdict;

pub(in crate::notes) use self::change::Added;
pub(in crate::notes) use self::conserve::{conserves, supports, with_see_also};
pub(in crate::notes) use self::headings::{handle_of, headings};
pub(in crate::notes) use self::join::{
    append_claim, apply_part_text, is_accepted, is_listed, set_part_of, with_reference,
    with_section,
};
pub use self::library::{Library, SectionHit};
pub(in crate::notes) use self::link::section_ref;
pub use self::link::{AttachRequest, attach_note};
pub use self::part::{PartRequest, Verb, write_part};
pub(in crate::notes) use self::part::{log_is_usable, read_body};
pub(in crate::notes) use self::section::bumped;
pub(in crate::notes) use self::units::{
    fingerprint, is_current, note_fingerprint, short_digest, unit_texts,
};
pub(in crate::notes) use self::verdict::{
    Loaded, Part as Section, is_summary, load, load_one, part_is_clean, summary_is_clean,
};

use self::covered::covered_by;
use self::plan::{Options, Plan, plan};
pub(in crate::notes) use self::plan::{is_handle, render};
use super::topics::Topics;
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer, done, screen};
use crate::usage::{self, Json};
use std::io::Write;
use std::path::Path;

const STORE_MARKER: &str = "mem-store.yaml";
const FOLDER: &str = "syntheses";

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

/// The decisions that need the store; `Defer` when Python must answer. Nothing has been written.
fn decide(call: &Request, root: &Path, summary: &str) -> Result<Plan, Outcome> {
    let known = Topics::load(root).or_else(|_| defer("topics Python words itself"))?;
    let folder = root.join(FOLDER);
    let covered = covered_by(&folder).or_else(|_| defer("a synthesis Python reads differently"))?;
    let options = Options {
        title: call.title,
        topics: call.topics,
        slug: call.slug,
        summary,
        today: call.today,
    };
    let planned = plan(&options, &known, &covered).or_else(defer)?;
    let folder_ok = match std::fs::symlink_metadata(&folder) {
        Ok(meta) => meta.is_dir(),
        Err(_) => files::is_dir(root),
    };
    let target = root.join(&planned.rel);
    if !folder_ok || std::fs::symlink_metadata(&target).is_ok() {
        return defer("a path Python refuses or cannot make");
    }
    Ok(planned)
}

fn failed(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// The side effects in Python's order: the folder, then the file, never over another.
fn write(root: &Path, planned: &Plan) -> Result<(), Outcome> {
    let target = root.join(&planned.rel);
    let folder = target.parent().unwrap_or(root);
    if let Err(error) = std::fs::create_dir_all(folder) {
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
    let Some(root) = call
        .store
        .filter(|s| s.is_dir() && s.join(STORE_MARKER).is_file())
    else {
        return Outcome::Defer("no writable store".to_owned());
    };
    let Some(summary) = call
        .summary_file
        .map_or(Some(String::new()), |source| read_body(source, call.stdin))
    else {
        return Outcome::Defer("a summary Python reads differently or refuses".to_owned());
    };
    // Python scans the title and the summary for a secret, the title, slug and summary for a forbidden term.
    let screened = match screen(
        call.env,
        (&[call.title, &summary], &[call.title, call.slug, &summary]),
        "synthesis",
        true,
        call.approved,
    ) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let planned = match decide(call, root, &summary) {
        Ok(planned) => planned,
        Err(outcome) => return outcome,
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
