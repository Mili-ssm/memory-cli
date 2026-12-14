//! `mem curate --new-since`, the memory half (`commands/curate.py`: `_curate_new_since`): the files of the live
//! global memories written by a person, and the time the last curation pass of the global folder ended.
//!
//! The notes half (the notes of the store, the integrate log, the file times) is the caller's: it sits above
//! `memories` in the module order.

use super::Call;
use crate::files::{is_dir, resolve};
use crate::memories::curation::Passes;
use crate::memories::search::Folders;
use crate::memories::{Outcome, Scope, defer_unported, load_memories};
use jiff::tz::TimeZone;
use std::path::PathBuf;

/// What the memory half of the count holds.
pub struct MemoryFiles {
    /// The files of the live global memories no pipeline wrote (`origin` empty), in file order.
    pub paths: Vec<PathBuf>,
    /// The local midnight after the day of the last pass over the global folder, as `datetime.timestamp()` gives it.
    pub after_pass: Option<f64>,
}

/// The local midnight that starts `day`, in epoch seconds; `None` for a day that is not a date, one past the last
/// date, or a midnight the time zone repeats or skips (Python's `timestamp()` picks one by the platform's rule).
fn local_midnight(day: &str, zone: &TimeZone) -> Option<f64> {
    let date: jiff::civil::Date = day.parse().ok()?;
    let start = date.at(0, 0, 0, 0);
    let zoned = zone.to_ambiguous_zoned(start).unambiguous().ok()?;
    #[allow(
        clippy::cast_precision_loss,
        reason = "the seconds of any date fit a double exactly"
    )]
    Some(zoned.timestamp().as_second() as f64)
}

/// The day after `day`, `None` where Python's date arithmetic overflows.
fn day_after(day: &str) -> Option<String> {
    let date: jiff::civil::Date = day.parse().ok()?;
    Some(date.tomorrow().ok()?.strftime("%Y-%m-%d").to_string())
}

/// The global memory files and the end of the last pass, in the time `zone`; `Err` is the hand-over, decided
/// before anything is read further.
///
/// # Errors
/// An [`Outcome`] deferral for a location, state file or local time only Python resolves.
pub fn memory_files(call: &Call<'_>, zone: &TimeZone) -> Result<MemoryFiles, Outcome> {
    // Python resolves the global folder only: a project that cannot be reached is not looked at
    let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
        return defer_unported("a location Python resolves with side effects");
    };
    let Ok(global) = folders.memories_root(call.store) else {
        return defer_unported("a global folder Python resolves differently");
    };
    let Some(folder) = global.filter(|folder| is_dir(folder)) else {
        return Ok(MemoryFiles {
            paths: Vec::new(),
            after_pass: None,
        });
    };
    let Ok(passes) = Passes::read(call.env) else {
        return defer_unported("a state file only Python's json reads");
    };
    let Some(key) = resolve(&folder).to_str().map(str::to_owned) else {
        return defer_unported("a folder path that is not UTF-8");
    };
    let after_pass = match passes.get(&key) {
        Some(last) => {
            let next = day_after(last).and_then(|next| local_midnight(&next, zone));
            match next {
                Some(at) => Some(at),
                None => return defer_unported("a pass day whose local midnight Python picks"),
            }
        }
        None => None,
    };
    let paths = load_memories(&folder, Scope::Global)
        .into_iter()
        .filter(|m| m.error.is_none() && m.is_live(call.today) && m.origin.is_none())
        .filter_map(|m| m.path)
        .collect();
    Ok(MemoryFiles { paths, after_pass })
}
