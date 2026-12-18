//! The text of a page for the quote check (`web.fetch_text`) over [`net::fetch`](crate::net::fetch): the visible text
//! of an HTML page, a plain text as it is, a PDF through `pdftotext`; any other type is not checked.
//!
//! The reader of the page is the one the stored source text uses (`py::html_text`), without its page-furniture
//! filter: a quote may sit in a navigation block. The charset is the one the `Content-Type` header names, read as
//! Python does; a codec this port does not decode makes the page `not checked` (stricter than Python).

use crate::net::connect::Connector;
use crate::net::fetch::{FetchError, Options, TOTAL_DEADLINE, fetch_raw};
use crate::net::resolver::Resolver;
use crate::py;
use crate::py::html_text::{decode_replacing, html_text};
use std::cell::Cell;
use std::time::Duration;

/// `MAX_BYTES`: the most bytes read of a text page.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// `MAX_PDF_BYTES`.
pub const MAX_PDF_BYTES: usize = 8 * 1024 * 1024;

/// A page that could not be used, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageError {
    /// `FetchRefusedError`: the address, the scheme, the sandbox or a redirect is not allowed.
    Refused(String),
    /// `NotCheckedError`: the type or the charset cannot be read; the message reads `not checked: <type>`.
    NotChecked(String),
    /// `FetchFailedError`, `OSError` or `ValueError`: the network or the server failed.
    Failed(String),
}

impl PageError {
    /// The reason a row that names the page is dropped with (`_fetch_page`).
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            PageError::Refused(text) => format!("fetch refused: {text}"),
            PageError::NotChecked(text) => text.clone(),
            PageError::Failed(text) => format!("fetch failed: {text}"),
        }
    }
}

impl From<FetchError> for PageError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Refused(text) => PageError::Refused(text),
            FetchError::Failed(text) => PageError::Failed(text),
            FetchError::Limit(text) => PageError::NotChecked(text),
        }
    }
}

/// What a call of [`fetch_text`] is allowed: the sandbox, hosts that skip the address check on the first hop (a
/// local test page) and the total deadline (`None`: the default).
#[derive(Debug, Clone, Copy, Default)]
pub struct Call<'a> {
    pub sandboxed: bool,
    pub allow_hosts: &'a [String],
    pub deadline: Option<Duration>,
}

/// Reads PDF bytes as text (`pdftotext`); its absence means a PDF is not checked.
pub type PdfReader<'a> = &'a dyn Fn(&[u8]) -> Result<String, PageError>;

/// A text type: `text/*`, XHTML, XML or JSON.
fn is_text_type(ctype: &str) -> bool {
    ctype.starts_with("text/")
        || matches!(
            ctype,
            "application/xhtml+xml" | "application/xml" | "application/json"
        )
}

/// `_charset`: the `charset` parameter of a lowercased `Content-Type` header (`utf-8` when absent); the last one wins.
fn charset(header: &str) -> &str {
    let mut charset = "utf-8";
    for piece in header.split(';').skip(1) {
        let (key, value) = piece.split_once('=').unwrap_or((piece, ""));
        let value = py::strip(value);
        if py::strip(key) == "charset" && !value.is_empty() {
            charset = value.trim_matches(['"', '\'']);
        }
    }
    charset
}

/// `fetch_text`: the visible text of a page, through `fetch_raw`: 3 redirects at most, 2 MB read at most (8 MB for a
/// PDF, which `pdf` reads when there is one; else it is not checked); any other non-text type is not checked.
///
/// # Errors
/// [`PageError`]: refused, not checked or failed.
pub fn fetch_text(
    url: &str,
    call: &Call<'_>,
    pdf: Option<PdfReader<'_>>,
    resolver: &dyn Resolver,
    connector: &dyn Connector,
) -> Result<String, PageError> {
    let is_pdf = Cell::new(false);
    let limit_for = |ctype: &str| {
        is_pdf.set(ctype == "application/pdf" && pdf.is_some());
        if !(is_pdf.get() || is_text_type(ctype)) {
            let shown = if ctype.is_empty() {
                "unknown type"
            } else {
                ctype
            };
            return Err(format!("not checked: {shown}"));
        }
        Ok(if is_pdf.get() {
            MAX_PDF_BYTES
        } else {
            MAX_BYTES
        })
    };
    let options = Options {
        sandboxed: call.sandboxed,
        deadline: call.deadline.unwrap_or(TOTAL_DEADLINE),
        allow_hosts: call.allow_hosts,
        ..Options::default()
    };
    let (raw, header) = fetch_raw(url, &limit_for, &options, resolver, connector)?;
    if let (true, Some(read)) = (is_pdf.get(), pdf) {
        return read(&raw);
    }
    let text = decode_replacing(&raw, charset(&header))
        .map_err(|error| PageError::NotChecked(format!("not checked: charset {}", error.codec)))?;
    let ctype = py::strip(header.split(';').next().unwrap_or_default());
    Ok(if matches!(ctype, "text/html" | "application/xhtml+xml") {
        html_text(&text, false)
    } else {
        text
    })
}
