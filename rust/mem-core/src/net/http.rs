//! One HTTP/1.1 `GET` over one fresh connection to a [`Checked`] target: the request line and headers as Python's
//! `http.client` sends them in `research/web.py` `_exchange`, and the response's status, headers and body under the
//! limits of `_body` / `_read`.
//!
//! - The request is built from the `Checked` accessors alone (target, `Host`), never from the URL text; a byte that
//!   would split the request is refused. `Accept-Encoding: identity` and `Connection: close` (ours: Python sends no `Connection` header; the connection is
//!   single-use and a body with no length ends at the close); no decompression
//!   anywhere, so a server that compresses anyway gets its bytes returned as sent.
//! - The response is parsed strictly (see `head` and `body`); anything malformed is an error, never a guess.
//! - The body is read only for a `200` (Python reads nothing else); `limit_for(content type)` gives its byte limit.
//!   Past the limit, [`Over::Truncate`] cuts the body there (and stops reading), [`Over::Fail`] is an error.
//! - `deadline` bounds the whole request (connect, TLS handshake, headers, body) through the connector; the
//!   per-operation `timeout` alone would let a server that drips bytes keep the call alive for ever.
//! - Not here: the redirect loop, the deadline across hops, the sandbox refusal (the caller's).
//! - A body that ends with the close of an HTTPS connection (no length, not chunked) accepts a close without TLS
//!   `close_notify` as its end, as Python does: an attacker on the path can cut such a body short. A framed body
//!   (length or chunked) that comes up short is an error.
//!
//! Header values are decoded as latin-1 (what `http.client` does), so a `Location` byte above ASCII shows up as a
//! character above ASCII for the next step to refuse or join; nothing is stripped or "fixed".

use std::fmt;
use std::io::{self, BufReader, Write};
use std::time::{Duration, Instant};

use super::connect::Connector;
use super::guard::Checked;

mod body;
mod head;

/// The `Accept` of `research/web.py` `_call`.
pub const DEFAULT_ACCEPT: &str = "text/html,text/plain,application/pdf";
/// The `User-Agent` of `research/web.py` `_call`.
pub const DEFAULT_USER_AGENT: &str = "mem-research";

/// What a body past its limit does (`fetch_raw`'s `over`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Truncate,
    Fail,
}

/// How one request is made.
pub struct Options<'a> {
    pub accept: &'a str,
    pub user_agent: &'a str,
    /// Per socket operation (connect, each read, each write).
    pub timeout: Duration,
    pub over: Over,
    /// The byte limit for a content type (lowercase, parameters cut); its error ends the request with that text.
    pub limit_for: &'a dyn Fn(&str) -> Result<usize, String>,
}

/// A failed request; the text says why (Python's `FetchFailedError` message).
#[derive(Debug, PartialEq, Eq)]
pub struct HttpError(String);

impl HttpError {
    pub(super) fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub(super) fn from_io(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::new("timed out"),
            _ => Self(error.to_string()),
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What came back. `body` is empty unless the status is 200.
#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// In the order received, names as sent, values latin-1 decoded and trimmed.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// `HTTPResponse.getheader(name)`: every value of the header (name compared without case), joined with `, `.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<&str> = self
            .headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect();
        (!values.is_empty()).then(|| values.join(", "))
    }
}

/// Bytes that may not appear in a request header value or the `Host` (they could split or reshape the request).
fn unsendable(text: &str) -> bool {
    text.bytes().any(|b| !(0x20..0x7f).contains(&b))
}

/// The request as bytes: Python's header order (`Accept`, `User-Agent`, `Host`, `Accept-Encoding`), then
/// `Connection: close`.
fn request_bytes(target: &Checked, options: &Options) -> Result<Vec<u8>, HttpError> {
    let host = target.host_header();
    if [options.accept, options.user_agent, host]
        .into_iter()
        .any(unsendable)
        || host.contains(' ')
    {
        return Err(HttpError::new("invalid request header"));
    }
    Ok(format!(
        "GET {} HTTP/1.1\r\nAccept: {}\r\nUser-Agent: {}\r\nHost: {host}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        target.request_target(),
        options.accept,
        options.user_agent,
    )
    .into_bytes())
}

/// The `Content-Type` as `_body` reads it: lowercase, parameters cut, trimmed.
fn media_type(response_headers: &Response) -> String {
    let header = response_headers
        .header("content-type")
        .unwrap_or_default()
        .to_lowercase();
    header.split(';').next().unwrap_or("").trim().to_owned()
}

/// One request to the checked target over one fresh connection, closed when this returns.
///
/// # Errors
///
/// A connect, TLS, read or write failure (a timeout, or the deadline passing, is `timed out`), a malformed response, a refused limit or a
/// body past its limit under [`Over::Fail`].
pub fn get(
    connector: &dyn Connector,
    target: &Checked,
    options: &Options,
    deadline: Instant,
) -> Result<Response, HttpError> {
    let request = request_bytes(target, options)?;
    let tls_name = (target.scheme() == "https").then(|| target.server_name());
    let mut stream = connector
        .connect(target.address(), tls_name, options.timeout, deadline)
        .map_err(|e| HttpError::from_io(&e))?;
    stream
        .write_all(&request)
        .and_then(|()| stream.flush())
        .map_err(|e| HttpError::from_io(&e))?;
    let mut reader = BufReader::new(stream);
    let head = head::read(&mut reader)?;
    let mut response = Response {
        status: head.status,
        headers: head.headers,
        body: Vec::new(),
    };
    if response.status == 200 {
        let limit = (options.limit_for)(&media_type(&response)).map_err(HttpError::new)?;
        let framing = head::framing(&response.headers)?;
        response.body = body::read(&mut reader, framing, limit, options.over)?;
    }
    Ok(response)
}

#[cfg(test)]
mod tests;
