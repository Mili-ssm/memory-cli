//! `source.txt` from a folder's copies, for a folder that was just downloaded into (`_write_text_copy`): the largest
//! HTML copy converted by `html_to_text`, else the largest PDF converted by `pdftotext`.
//!
//! Nothing here can hand the run over: a page is already on disk. A page whose charset this port does not decode
//! (FS2's `UnsupportedCharset`) keeps its HTML, writes no text and says so in its reason, naming the command that
//! converts it (`--text-only` hands that folder to Python); the PDF fallback is not tried, because Python would have
//! converted that page. This is a known functional difference: Python decodes e.g. `shift_jis` there and writes
//! `source.txt`. More native codecs are backlog (issue #326).

use super::folder::{Folder, Source};
use super::pdftotext;
use crate::config::Env;
use crate::files;
use crate::platform::safe_io;
use crate::py::{self, html_text::html_to_text};
use std::path::Path;

/// `MIN_TEXT_WORDS`: a shorter conversion is a shell page (script-rendered, paywalled), not a source text.
pub(super) const MIN_TEXT_WORDS: usize = 200;

/// The reason of a page whose text is too short.
pub(super) fn too_short() -> String {
    format!("page has under {MIN_TEXT_WORDS} words of text")
}

/// `safe_io.replace_file(folder / "source.txt", text)`, the reason on failure.
pub(super) fn write_text(folder: &Path, text: &str) -> Result<(), String> {
    let target = folder.join("source.txt");
    safe_io::replace_file(&target, text.as_bytes(), None)
        .map_err(|error| files::io_error(&target, &error).message)
}

/// How building the text from a page ended.
enum Page {
    Written,
    /// Too short a text: the PDF, if any, is tried next.
    Short,
    /// An error (Python's `OSError` leaves `_write_text_copy` at once) or an unsupported charset: the reason ends it.
    Stopped(String),
}

/// `_text_from_page`.
fn text_from_page(folder: &Path, rel: &str, page: &str) -> Page {
    let path = folder.join(page);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => return Page::Stopped(files::io_error(&path, &error).message),
    };
    let text = match html_to_text(&bytes) {
        Ok(text) => text,
        Err(unsupported) => {
            return Page::Stopped(format!(
                "{unsupported} here; run mem fetch-sources --text-only {rel} to convert it"
            ));
        }
    };
    if py::word_count(&text) < MIN_TEXT_WORDS {
        return Page::Short;
    }
    write_text(folder, &text).map_or_else(Page::Stopped, |()| Page::Written)
}

/// `_text_from_pdf`: `None` when `source.txt` was written, else the reason.
fn text_from_pdf(folder: &Path, pdf: String, env: &Env, cwd: &Path) -> Option<String> {
    let source = Source { pdf, folder };
    match pdftotext::job(env, &source) {
        Ok(Some(job)) => pdftotext::run(&job, env, cwd).err(),
        // `Err` is the Windows hand-over, which `pdftotext::ready` already ruled out for a run that downloads.
        _ => Some("pdftotext is not installed".to_owned()),
    }
}

/// `_write_text_copy`: `None` when `source.txt` was written, else the reason.
pub(super) fn write_text_copy(folder: &Path, rel: &str, env: &Env, cwd: &Path) -> Option<String> {
    let Ok(listing) = Folder::read(folder) else {
        return Some("the source folder cannot be listed".to_owned());
    };
    if listing.has_text() {
        return Some("the folder already holds a .txt".to_owned());
    }
    let mut reason = "no HTML or PDF copy".to_owned();
    if let Ok(Some(page)) = listing.largest_page() {
        match text_from_page(folder, rel, &page) {
            Page::Written => return None,
            Page::Stopped(why) => return Some(why),
            Page::Short => reason = too_short(),
        }
    }
    match listing.largest_pdf() {
        Ok(Some(pdf)) => text_from_pdf(folder, pdf, env, cwd),
        _ => Some(reason),
    }
}
