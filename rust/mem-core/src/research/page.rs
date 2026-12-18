//! The text of a page for the quote check (`web.fetch_text`) over [`net::fetch`](crate::net::fetch): the visible text
//! of an HTML page, a plain text as it is, a PDF through `pdftotext`; any other type is not checked.
//!
//! The reader of the page is the one the stored source text uses (`py::html_text`), without its page-furniture
//! filter: a quote may sit in a navigation block. The charset is the one the `Content-Type` header names, read as
//! Python does; a codec this port does not decode makes the page `not checked` (stricter than Python).

use super::pdf::Pdftotext;
use crate::config::Env;
use crate::net::connect::Connector;
use crate::net::fetch::{FetchError, Options, TOTAL_DEADLINE, fetch_raw};
use crate::net::resolver::Resolver;
use crate::platform::sandbox;
use crate::py;
use crate::py::html_text::{decode_replacing, html_text};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// `MAX_BYTES`: the most bytes read of a text page.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// `MAX_PDF_BYTES`.
pub const MAX_PDF_BYTES: usize = 8 * 1024 * 1024;

/// The only ports a page is fetched on: a redirect must not turn the fetch into a request to another service.
const WEB_PORTS: [u16; 2] = [80, 443];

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

/// What a call of [`fetch_text`] is allowed: the sandbox and the hosts that skip the address check on the first hop
/// (a local test page). Built from the environment alone, so a sandboxed session cannot be left out.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    sandboxed: bool,
    allow_hosts: &'a [String],
}

impl<'a> Call<'a> {
    /// The call of the session `env` describes (`MEM_SANDBOX`); `allow_hosts` are the `--allow-host` values.
    #[must_use]
    pub fn from_env(env: &Env, allow_hosts: &'a [String]) -> Self {
        Self {
            sandboxed: sandbox::active(env),
            allow_hosts,
        }
    }
}

/// Reads PDF bytes as text (`pdftotext`) within the time left; its absence means a PDF is not checked.
pub type PdfReader<'a> = &'a dyn Fn(&[u8], Duration) -> Result<String, PageError>;

/// The page fetcher of the page check: [`fetch_text`] over a call, a PDF reader, a resolver and a connector. The
/// page check takes no other fetcher (a function it is handed could skip the address guard), so this is the only
/// way to fetch in a run.
pub struct PageFetcher<'a> {
    call: Call<'a>,
    pdf: Option<&'a Pdftotext>,
    resolver: &'a dyn Resolver,
    connector: &'a dyn Connector,
}

impl<'a> PageFetcher<'a> {
    #[must_use]
    pub fn new(
        call: Call<'a>,
        pdf: Option<&'a Pdftotext>,
        resolver: &'a dyn Resolver,
        connector: &'a dyn Connector,
    ) -> Self {
        Self {
            call,
            pdf,
            resolver,
            connector,
        }
    }

    /// Whether the guard reads `url` as the host of an `--allow-host` value: its first hop is fetched on any port.
    pub(super) fn names_host(&self, url: &str) -> bool {
        crate::net::url::split(url, "").is_ok_and(|parts| {
            let host = parts.host_info().hostname;
            self.call
                .allow_hosts
                .iter()
                .any(|named| named.to_lowercase() == host)
        })
    }

    /// The text of `url`, all of it done by `until`.
    ///
    /// # Errors
    /// [`PageError`], as [`fetch_text`].
    pub(super) fn fetch(&self, url: &str, until: Instant) -> Result<String, PageError> {
        let (call, resolver, connector) = (&self.call, self.resolver, self.connector);
        match self.pdf {
            Some(pdf) => {
                let read = |raw: &[u8], left: Duration| pdf.read(raw, left);
                fetch_text(url, call, until, Some(&read), resolver, connector)
            }
            None => fetch_text(url, call, until, None, resolver, connector),
        }
    }
}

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
/// PDF, which `pdf` reads when there is one; else it is not checked); any other non-text type is not checked. The
/// whole fetch, and the PDF reader after it, are done by `until`.
///
/// # Errors
/// [`PageError`]: refused, not checked or failed.
pub fn fetch_text(
    url: &str,
    call: &Call<'_>,
    until: Instant,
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
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(PageError::NotChecked("not checked: out of time".to_owned()));
    }
    // a host the owner named is fetched on any port on the first hop: `fetch_raw` makes that exception
    let options = Options {
        sandboxed: call.sandboxed,
        deadline: left.min(TOTAL_DEADLINE),
        allow_hosts: call.allow_hosts,
        ports: Some(&WEB_PORTS),
        ..Options::default()
    };
    let (raw, header) = fetch_raw(url, &limit_for, &options, resolver, connector)?;
    if let (true, Some(read)) = (is_pdf.get(), pdf) {
        return read(&raw, until.saturating_duration_since(Instant::now()));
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
