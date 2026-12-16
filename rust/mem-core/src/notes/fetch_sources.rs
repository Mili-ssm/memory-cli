//! `mem fetch-sources [--force] [--text-only] [PATH...]` (`commands/sources.py` `cmd_fetch_sources`,
//! `fetch_sources`, `build_missing_texts`). Functional parity with Python (owner ruling 2026-12-16): the same
//! downloads, files, refusals and per-note and summary lines; the text of an error that Python words with its
//! library or the OS is Rust's own.
//!
//! Everything that is decided before the first effect (the run only reads until then) may hand the whole call to
//! Python: an odd note or file name, a url `urlparse` may refuse, a folder Python cannot stat or list, a PDF
//! conversion that cannot be matched (Windows, a PATH that is not text), two notes that share a folder to convert,
//! and, for `--text-only`, a page whose charset FS2 does not decode. Once a download has started there is no
//! hand-over: a failure is the note's `failed` line.
//!
//! - `fetch`: paths that are not literature notes (`failed` lines), notes with no http(s) url, symlinked and cached
//!   folders (`skipped`, with or without `--force`), and the download of every other note (`download`): the pause
//!   before every request after the first, the page, `source.<ext>`, the PDF or HTML text.
//! - `--text-only`: folders that hold a `.txt`, no source, a symlink, an HTML page converted by `html_to_text` or
//!   a PDF converted by `pdftotext` (a child process with Python's arguments and 60 s timeout).
//!
//! Known difference: when `pdftotext` leaves a `source.txt` that is not UTF-8 (`-enc UTF-8` is not known to
//! do it), Python dies with an uncaught `UnicodeDecodeError` traceback; the effect has happened by then, so
//! it cannot be handed over, and Rust prints the error line alone and exits 1.
//!
//! Nothing is locked or logged: Python takes no lock and writes no usage line for this command.

mod download;
mod folder;
mod pdftotext;
mod text_copy;

use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer_unported, done};
use crate::net::url::split;
use crate::notes::discover::stat_raises;
use crate::notes::meta::get;
use crate::notes::{Note, discover_notes};
use crate::py::{self, html_text::html_to_text};
use crate::yaml::Value;
pub use download::{Network, Page, fetch_page};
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
    /// The network and the pause of a download.
    pub network: &'a Network<'a>,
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

fn source_folder(call: &Request, note: &Note) -> Result<PathBuf, Outcome> {
    if files::has_stand_in(&note.rel) {
        return defer_unported("a note name Python prints with its raw bytes");
    }
    Ok(call.store.join(SOURCES_DIR).join(stem(&note.rel)))
}

/// `_http_url`: the note's url when `urlparse` reads an http(s) scheme; `Err` is the hand-over for a url Python's
/// `urlparse` may refuse (it then ends with a traceback).
fn http_url(note: &Note) -> Result<Option<&str>, Outcome> {
    let Some(url) = url_of(note) else {
        return Ok(None);
    };
    if urlparse_may_raise(url) {
        return defer_unported("a url Python's urlparse may refuse");
    }
    if !may_be_http(url) {
        return Ok(None);
    }
    let Ok(parts) = split(url, "") else {
        return defer_unported("a url Python's urlparse may refuse");
    };
    Ok(matches!(parts.scheme.as_str(), "http" | "https").then_some(url))
}

/// Why a note's folder rules out a download (`_fetch_refusal`), judged from the folder as it is now.
fn refusal(call: &Request, note: &Note, folder: &Path) -> Option<(Counter, String)> {
    let name = stem(&note.rel);
    if files::is_link(folder) {
        let line = format!("failed {}: {SOURCES_DIR}/{name} is a symlink", note.rel);
        return Some((Counter::Failed, line));
    }
    if call.force || !files::is_dir(folder) {
        return None;
    }
    let cached = match Folder::read(folder) {
        Ok(listing) => listing.has_regular_entry(),
        Err(_) => return None,
    };
    cached.then(|| {
        (
            Counter::Skipped,
            format!("skipped {} (already cached)", note.rel),
        )
    })
}

/// One note of a `fetch` run, judged before the first effect.
struct Target<'a> {
    note: &'a Note,
    folder: PathBuf,
    /// The url to download (`None`: `url must start with http:// or https://`).
    url: Option<&'a str>,
}

/// The hand-over checks of every note, from reads alone; the urls are parsed only for a note that reaches that step
/// (a symlinked or cached folder never does, and cannot stop doing so within the run).
fn targets<'a>(call: &Request, notes: &'a [Note]) -> Result<Vec<Target<'a>>, Outcome> {
    let mut found = Vec::new();
    for note in notes {
        let folder = source_folder(call, note)?;
        if files::stat_raises(&folder) {
            return defer_unported("a source folder Python cannot stat");
        }
        if !call.force && files::is_dir(&folder) && !files::is_link(&folder) {
            Folder::read(&folder)?;
        }
        let url = if refusal(call, note, &folder).is_some() {
            None
        } else {
            http_url(note)?
        };
        found.push(Target { note, folder, url });
    }
    if found.iter().any(|target| target.url.is_some()) {
        pdftotext::ready(call.env, call.store)?;
    }
    Ok(found)
}

#[derive(Clone, Copy)]
enum Counter {
    Failed,
    Skipped,
    Fetched,
}

/// `_fetch_one`: the counter and line of one note, and whether a request went out.
fn fetch_one(call: &Request, target: &Target, paused: bool) -> (Counter, String, bool) {
    if let Some((counter, line)) = refusal(call, target.note, &target.folder) {
        return (counter, line, false);
    }
    let Some(url) = target.url else {
        let line = format!(
            "failed {}: url must start with http:// or https://",
            target.note.rel
        );
        return (Counter::Failed, line, false);
    };
    let cwd = (call.env, call.cwd);
    let (kind, line) =
        download::fetch_one(target.note, &target.folder, url, paused, call.network, cwd);
    let counter = if kind == "fetched" {
        Counter::Fetched
    } else {
        Counter::Failed
    };
    (counter, line, true)
}

fn fetch(call: &Request, notes: &[Note], mut lines: Vec<String>) -> Outcome {
    let targets = match targets(call, notes) {
        Ok(targets) => targets,
        Err(outcome) => return outcome,
    };
    let (mut fetched, mut skipped, mut failed) = (0, 0, lines.len());
    let mut requested = false;
    for target in &targets {
        let (counter, line, went_out) = fetch_one(call, target, requested);
        lines.push(line);
        match counter {
            Counter::Fetched => fetched += 1,
            Counter::Skipped => skipped += 1,
            Counter::Failed => failed += 1,
        }
        requested |= went_out;
    }
    lines.push(format!(
        "fetched {fetched}, skipped {skipped}, failed {failed}"
    ));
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
    /// `source.txt` is written in this folder from this text (an HTML copy converted by `html_to_text`); the third
    /// field is the text file's path, for the check that no two notes write the same one.
    Page(String, PathBuf, String),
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
    let mut reason = "no HTML or PDF copy".to_owned();
    if let Some(page) = listing.largest_page()? {
        let path = folder.join(&page);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => return Ok(Step::Without(files::io_error(&path, &error).message)),
        };
        let Ok(text) = html_to_text(&bytes) else {
            return defer_unported("a page charset this port does not decode");
        };
        if py::word_count(&text) >= text_copy::MIN_TEXT_WORDS {
            let Some(target) = files::path_text(&folder.join("source.txt")) else {
                return defer_unported("a path Python words differently");
            };
            return Ok(Step::Page(text, folder, target));
        }
        reason = text_copy::too_short();
    }
    match listing.largest_pdf()? {
        None => Ok(Step::Without(reason)),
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
    let texts = steps.iter().filter_map(|(_, step)| match step {
        Step::Convert(job) => Some(job.text.as_str()),
        Step::Page(_, _, target) => Some(target.as_str()),
        _ => None,
    });
    if pdftotext::shares_a_text(texts) {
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
            Step::Page(text, folder, _) => match text_copy::write_text(&folder, &text) {
                Ok(()) => {
                    lines.push(format!(
                        "text {} ({} words)",
                        note.rel,
                        py::word_count(&text)
                    ));
                    written += 1;
                    continue;
                }
                Err(reason) => reason,
            },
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
