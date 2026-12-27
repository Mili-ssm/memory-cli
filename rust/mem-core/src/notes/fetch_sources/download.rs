//! The download of one note (`_download`, `_source_extension`, `_download_source`, `_fetched_line`): fetch the
//! page, name the copy, drop the folder's other `source.*`, write `source.<ext>`, then build `source.txt`.
//!
//! The network and the pause between downloads reach this module as [`Network`], so a test gives it a fake page
//! and a pause it only records.

use super::folder::{Folder, Source, suffix_lower};
use super::{pdftotext, text_copy};
use crate::config::Env;
use crate::files;
use crate::net::connect::Direct;
use crate::net::fetch::{FetchError, Options, Over, fetch_raw};
use crate::net::url;
use crate::notes::Note;
use crate::platform::resolver::SystemResolver;
use crate::platform::safe_io;
use std::path::Path;
use std::time::Duration;

/// `FETCH_TIMEOUT`: seconds per socket operation.
const TIMEOUT: Duration = Duration::from_secs(30);
/// `FETCH_DEADLINE`: seconds for one download, all redirects together.
const DEADLINE: Duration = Duration::from_secs(120);
/// `FETCH_PAUSE`: the wait before every request after the first.
pub(super) const PAUSE: Duration = Duration::from_secs(1);
/// `FETCH_MAX_BYTES`: larger sources stay online only.
const MAX_BYTES: usize = 50 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;
/// `_USER_AGENT`.
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:128.0) Gecko/20100101 Firefox/128.0";

/// A page: its bytes and its Content-Type.
pub type Page = (Vec<u8>, String);

/// What a download needs from outside: the page of a URL (`Err` is the text after `failed <note>:`) and the pause.
pub struct Network<'a> {
    pub fetch: &'a dyn Fn(&str) -> Result<Page, String>,
    pub pause: &'a dyn Fn(Duration),
}

/// `_download` over the real network: the address-checked transport, with Python's options. `sandboxed` is
/// `MEM_SANDBOX=1`, which refuses before anything else.
///
/// # Errors
/// The text of the `FetchError`.
pub fn fetch_page(url: &str, sandboxed: bool) -> Result<Page, String> {
    let options = Options {
        sandboxed,
        over: Over::Fail,
        deadline: DEADLINE,
        max_redirects: MAX_REDIRECTS,
        timeout: TIMEOUT,
        accept: "*/*",
        user_agent: USER_AGENT,
        ..Options::default()
    };
    fetch_raw(url, &|_| Ok(MAX_BYTES), &options, &SystemResolver, &Direct)
        .map_err(|error: FetchError| error.to_string())
}

/// The extension of the copy: from the Content-Type, else from the URL's path suffix, else `html`.
fn source_extension(url: &str, content_type: &str) -> &'static str {
    let mime = crate::py::strip(content_type.split(';').next().unwrap_or_default()).to_lowercase();
    match mime.as_str() {
        "application/pdf" => return "pdf",
        "text/html" | "application/xhtml+xml" => return "html",
        "text/plain" => return "txt",
        _ => {}
    }
    match suffix_lower(&last_name(&url_path(url))).as_str() {
        ".pdf" => "pdf",
        ".txt" => "txt",
        _ => "html",
    }
}

/// `urlparse(url).path`: `urlsplit`'s path without the `;params` of its last segment.
fn url_path(url: &str) -> String {
    let path = url::split(url, "")
        .map(|parts| parts.path)
        .unwrap_or_default();
    let from = path.rfind('/').unwrap_or(0);
    match path[from..].find(';') {
        Some(at) => path[..from + at].to_owned(),
        None => path,
    }
}

/// `Path(path).name`: the last component, empty components and `.` dropped.
fn last_name(path: &str) -> String {
    path.split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or_default()
        .to_owned()
}

/// `folder.glob("source.*")`: every entry whose name starts with `source.`.
fn source_copies(folder: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("source."))
        .map(|entry| entry.path())
        .collect()
}

/// `_download_source`: the extension of the copy written, or the reason it failed.
fn download_source(folder: &Path, url: &str, network: &Network) -> Result<&'static str, String> {
    let (data, content_type) = (network.fetch)(url)?;
    // a stored source is never replaced by an empty one
    if data.is_empty() {
        return Err("the server sent an empty answer".to_owned());
    }
    let ext = source_extension(url, &content_type);
    std::fs::create_dir_all(folder).map_err(|error| files::io_error(folder, &error).message)?;
    if ext == "txt" {
        let listing = Folder::read(folder)?;
        if listing.has_text_besides_source() {
            return Err("the folder already holds a .txt".to_owned());
        }
    }
    // the new copy is written before the old ones go, so a failed write keeps them
    let target = folder.join(format!("source.{ext}"));
    safe_io::replace_file(&target, &data, None)
        .map_err(|error| files::io_error(&target, &error).message)?;
    for old in source_copies(folder) {
        if old != target {
            std::fs::remove_file(&old).map_err(|error| files::io_error(&old, &error).message)?;
        }
    }
    Ok(ext)
}

/// `_fetched_line`: the output line of a fetched note; a page is converted to text, and a failure noted.
fn fetched_line(note: &Note, folder: &Path, ext: &str, env: &Env, cwd: &Path) -> String {
    if ext == "pdf" {
        convert_pdf(folder, env, cwd);
    }
    let line = format!("fetched {}", note.rel);
    if ext != "html" {
        return line;
    }
    match text_copy::write_text_copy(folder, env, cwd) {
        None => line,
        Some(reason) => format!("{line} (no text: {reason})"),
    }
}

/// A fetched PDF is converted when `pdftotext` is installed and the folder holds no `.txt`; the outcome is not
/// looked at (Python suppresses it).
fn convert_pdf(folder: &Path, env: &Env, cwd: &Path) {
    let Ok(listing) = Folder::read(folder) else {
        return;
    };
    if listing.has_text() {
        return;
    }
    let source = Source {
        pdf: "source.pdf".to_owned(),
        folder,
    };
    if let Ok(Some(job)) = pdftotext::job(env, &source) {
        let _ = pdftotext::run_child(&job, env, cwd);
    }
}

/// `_fetch_one` after the checks: the pause when a request went out before, the download, and the line.
pub(super) fn fetch_one(
    note: &Note,
    folder: &Path,
    url: &str,
    paused: bool,
    network: &Network,
    (env, cwd): (&Env, &Path),
) -> (&'static str, String) {
    if paused {
        (network.pause)(PAUSE);
    }
    match download_source(folder, url, network) {
        Ok(ext) => ("fetched", fetched_line(note, folder, ext, env, cwd)),
        Err(reason) => ("failed", format!("failed {}: {reason}", note.rel)),
    }
}

#[cfg(test)]
mod tests;
