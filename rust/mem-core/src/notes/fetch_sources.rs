//! `mem fetch-sources [--force] [--text-only] [PATH...]` (`commands/sources.py` `cmd_fetch_sources`,
//! `fetch_sources`, `build_missing_texts`), for the runs that need neither a download nor an HTML conversion.
//!
//! The whole run is judged before the first effect (the run only reads until then): a note whose url would be
//! downloaded, and a folder whose text would come from an HTML copy, hand the whole call to Python. What is
//! answered here:
//!
//! - paths that are not literature notes (`failed` lines), notes with no http(s) url, symlinked folders and
//!   cached folders (`skipped`, with or without `--force`);
//! - `--text-only` over folders that hold a `.txt`, no source, a symlink, or a PDF that `pdftotext` converts
//!   (a child process with Python's arguments and 60 s timeout), and the summary lines.
//!
//! Known difference: when `pdftotext` leaves a `source.txt` that is not UTF-8 (`-enc UTF-8` is not known to
//! do it), Python dies with an uncaught `UnicodeDecodeError` traceback; the effect has happened by then, so
//! it cannot be handed over, and Rust prints the error line alone and exits 1.
//!
//! The pause between downloads belongs to the download, which is not here. Nothing is locked or logged: Python
//! takes no lock and writes no usage line for this command.

mod folder;
mod pdftotext;

use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer_unported, done};
use crate::notes::discover::stat_raises;
use crate::notes::meta::get;
use crate::notes::{Note, discover_notes};
use crate::yaml::Value;
use folder::{Folder, Source};
use pdftotext::{Converted, Job};
use std::path::{Path, PathBuf};

/// The folder below the store that holds each literature note's fetched sources (`common.SOURCES_DIR`).
const SOURCES_DIR: &str = ".sources";

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    /// The store as `--root` named it (Python hands `pdftotext` paths built from it).
    pub store: &'a Path,
    /// The working folder `pdftotext` runs in.
    pub cwd: &'a Path,
    pub paths: &'a [String],
    pub force: bool,
    pub text_only: bool,
}

/// The literature notes to work on, and the `failed` line of each path that is not one.
fn literature_notes(call: &Request) -> Result<(Vec<Note>, Vec<String>), Outcome> {
    if stat_raises(call.store) {
        return defer_unported("a note file Python cannot stat");
    }
    let notes: Vec<Note> = discover_notes(call.store)
        .into_iter()
        .filter(|note| note.kind == "literature")
        .collect();
    if call.paths.is_empty() {
        return Ok((notes, Vec::new()));
    }
    let mut chosen = Vec::new();
    let mut failed = Vec::new();
    for path in call.paths {
        match notes.iter().find(|note| note.rel == *path) {
            Some(note) => chosen.push(note.clone()),
            None => failed.push(format!("failed {path}: not a literature note")),
        }
    }
    Ok((chosen, failed))
}

/// The name of a note's source folder: its file name without the `.md` (`Path.stem`).
fn stem(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    &name[..name.len().saturating_sub(".md".len())]
}

/// The output of a run: its lines, printed one per line, and the exit code (1 when a path failed).
fn answer(lines: &[String], ok: bool) -> Outcome {
    done(
        format!("{}\n", lines.join("\n")),
        String::new(),
        i32::from(!ok),
    )
}

/// `fetch_sources`'s `_http_url` where the answer is "not a url to fetch"; `true` for any text `urlparse` could
/// read as an http(s) scheme (it drops tabs and line breaks anywhere and leading control characters and spaces).
fn may_be_http(url: &str) -> bool {
    let kept: String = url
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let kept = kept.trim_start_matches(|c: char| c <= ' ' || c.is_whitespace());
    kept.get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("http"))
}

/// Whether `urlparse` might raise `ValueError` on the text (Python then ends with a traceback): a `//` netloc
/// with a bracket (`Invalid IPv6 URL`, bracketed-host checks) or a non-ASCII character (NFKC check). Any `//`
/// form with those is handed over, not emulated.
fn urlparse_may_raise(url: &str) -> bool {
    let kept: String = url
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    kept.contains("//")
        && kept
            .chars()
            .any(|c| matches!(c, '[' | ']') || !c.is_ascii())
}

fn url_of(note: &Note) -> Option<&str> {
    match get(&note.meta, "url") {
        Some(Value::Str(url)) => Some(url),
        _ => None,
    }
}

fn has_http_url(note: &Note) -> bool {
    url_of(note).is_some_and(may_be_http)
}

fn source_folder(call: &Request, note: &Note) -> Result<PathBuf, Outcome> {
    if files::has_stand_in(&note.rel) {
        return defer_unported("a note name Python prints with its raw bytes");
    }
    Ok(call.store.join(SOURCES_DIR).join(stem(&note.rel)))
}

/// `_fetch_refusal` and the url check of `_fetch_one`: the counter and line of a note this run answers, or the
/// hand-over for a note that would be downloaded.
fn fetch_note(call: &Request, note: &Note) -> Result<(Counter, String), Outcome> {
    let folder = source_folder(call, note)?;
    let name = stem(&note.rel);
    if files::stat_raises(&folder) {
        return defer_unported("a source folder Python cannot stat");
    }
    if files::is_link(&folder) {
        let line = format!("failed {}: {SOURCES_DIR}/{name} is a symlink", note.rel);
        return Ok((Counter::Failed, line));
    }
    if !call.force && files::is_dir(&folder) && Folder::read(&folder)?.has_regular_entry() {
        return Ok((
            Counter::Skipped,
            format!("skipped {} (already cached)", note.rel),
        ));
    }
    if has_http_url(note) {
        return defer_unported("a source to download");
    }
    if url_of(note).is_some_and(urlparse_may_raise) {
        return defer_unported("a url Python's urlparse may refuse");
    }
    let line = format!(
        "failed {}: url must start with http:// or https://",
        note.rel
    );
    Ok((Counter::Failed, line))
}

#[derive(Clone, Copy)]
enum Counter {
    Failed,
    Skipped,
}

fn fetch(call: &Request, notes: &[Note], mut lines: Vec<String>) -> Outcome {
    let (mut failed, mut skipped) = (lines.len(), 0);
    for note in notes {
        match fetch_note(call, note) {
            Ok((counter, line)) => {
                lines.push(line);
                match counter {
                    Counter::Failed => failed += 1,
                    Counter::Skipped => skipped += 1,
                }
            }
            Err(outcome) => return outcome,
        }
    }
    lines.push(format!("fetched 0, skipped {skipped}, failed {failed}"));
    answer(&lines, failed == 0)
}

/// What `--text-only` does with one note's folder.
enum Step {
    /// No folder: no line, no count.
    Absent,
    /// A `.txt` is there already.
    Had,
    /// Nothing is written: the reason.
    Without(String),
    /// `source.txt` comes from a PDF.
    Convert(Job),
}

/// `_folder_text_status` up to the point a child process starts, from reads alone.
fn text_step(call: &Request, note: &Note) -> Result<Step, Outcome> {
    let folder = source_folder(call, note)?;
    let name = stem(&note.rel);
    if files::stat_raises(&folder) {
        return defer_unported("a source folder Python cannot stat");
    }
    if !files::is_dir(&folder) {
        return Ok(Step::Absent);
    }
    if files::is_link(&folder) {
        return Ok(Step::Without(format!("{SOURCES_DIR}/{name} is a symlink")));
    }
    let listing = Folder::read(&folder)?;
    if listing.has_text() {
        return Ok(Step::Had);
    }
    if listing.html_copy()? {
        return defer_unported("a page to convert to text");
    }
    match listing.largest_pdf()? {
        None => Ok(Step::Without("no HTML or PDF copy".to_owned())),
        Some(pdf) => {
            let source = Source {
                pdf,
                folder: &folder,
            };
            Ok(match pdftotext::job(call.env, &source)? {
                Some(job) => Step::Convert(job),
                None => Step::Without("pdftotext is not installed".to_owned()),
            })
        }
    }
}

/// Every note's step, from reads alone, or the hand-over.
fn text_steps<'a>(call: &Request, notes: &'a [Note]) -> Result<Vec<(&'a Note, Step)>, Outcome> {
    let mut steps = Vec::new();
    for note in notes {
        steps.push((note, text_step(call, note)?));
    }
    let jobs = steps.iter().filter_map(|(_, step)| match step {
        Step::Convert(job) => Some(job),
        _ => None,
    });
    if pdftotext::shares_a_text(jobs) {
        return defer_unported("two notes that share a source folder to convert");
    }
    Ok(steps)
}

/// The lines and counts of `--text-only`, the PDFs converted in order.
fn text_only(call: &Request, notes: &[Note], mut lines: Vec<String>) -> Outcome {
    let ok = lines.is_empty();
    let steps = match text_steps(call, notes) {
        Ok(steps) => steps,
        Err(outcome) => return outcome,
    };
    let (mut written, mut without, mut had) = (0, 0, 0);
    for (note, step) in steps {
        let reason = match step {
            Step::Absent => continue,
            Step::Had => {
                had += 1;
                continue;
            }
            Step::Without(reason) => reason,
            Step::Convert(job) => match pdftotext::convert(&job, call.env, call.cwd) {
                Converted::Words(words) => {
                    lines.push(format!("text {} ({words} words)", note.rel));
                    written += 1;
                    continue;
                }
                Converted::Reason(reason) => reason,
                Converted::Unreadable(error) => {
                    return done(String::new(), format!("{}\n", error.text()), 1);
                }
            },
        };
        lines.push(format!("no text {}: {reason}", note.rel));
        without += 1;
    }
    lines.push(format!(
        "text written {written}, without text {without}, already had text {had}"
    ));
    answer(&lines, ok)
}

/// Runs `mem fetch-sources`: the answer, or the hand-over (decided before anything is written).
#[must_use]
pub fn fetch_sources(call: &Request) -> Outcome {
    let (notes, lines) = match literature_notes(call) {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    if call.text_only {
        text_only(call, &notes, lines)
    } else {
        fetch(call, &notes, lines)
    }
}

#[cfg(test)]
mod tests;
