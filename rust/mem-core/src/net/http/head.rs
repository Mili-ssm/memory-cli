//! The status line and the headers of a response, and how its body is framed. Strict: a line that is not what
//! RFC 9112 allows, a header that cannot be told apart from another reading (`Content-Length` twice with different
//! numbers, `Transfer-Encoding` with `Content-Length`), or more than the limits of `http.client` is an error.

use std::io::BufRead;

use super::HttpError;

/// `http.client`'s `_MAXLINE` and `_MAXHEADERS`.
pub(super) const MAX_LINE: usize = 65536;
const MAX_HEADERS: usize = 100;
/// `100 Continue` responses skipped before the real one (Python loops without a bound).
const MAX_CONTINUE: usize = 8;

pub(super) struct Head {
    pub(super) status: u16,
    pub(super) headers: Vec<(String, String)>,
}

/// How the body ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Framing {
    Length(u64),
    Chunked,
    UntilClose,
}

/// One line without its terminator (`\n`, or `\r\n`); `None` at a clean EOF before any byte.
pub(super) fn read_line(reader: &mut impl BufRead) -> Result<Option<Vec<u8>>, HttpError> {
    read_line_max(reader, MAX_LINE)
}

/// [`read_line`] with a line limit of `max` bytes (the final `\n` is not counted, a `\r` before it is).
pub(super) fn read_line_max(
    reader: &mut impl BufRead,
    max: usize,
) -> Result<Option<Vec<u8>>, HttpError> {
    let mut line = Vec::new();
    let mut limited = std::io::Read::take(&mut *reader, max as u64 + 1);
    let count = limited
        .read_until(b'\n', &mut line)
        .map_err(|e| HttpError::from_io(&e))?;
    if count == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(HttpError::new(if line.len() > max {
            format!("got more than {max} bytes in a line")
        } else {
            "connection closed in the middle of a line".to_owned()
        }));
    }
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(Some(line))
}

fn malformed(what: &str) -> HttpError {
    HttpError::new(format!("malformed response: {what}"))
}

/// RFC 9112 section 2.2: a CR that does not end the line (a bare CR) is refused in the status line and the headers.
fn no_bare_cr(line: &[u8]) -> Result<(), HttpError> {
    if line.contains(&b'\r') {
        return Err(malformed("a bare CR in a line"));
    }
    Ok(())
}

/// `HTTP/1.0 200 OK`: version `HTTP/1.0` or `HTTP/1.1`, a three-digit status of 100 to 999, then a space or the end
/// (the reason is not read).
fn status_line(line: &[u8]) -> Result<u16, HttpError> {
    let rest = line
        .strip_prefix(b"HTTP/1.1")
        .or_else(|| line.strip_prefix(b"HTTP/1.0"))
        .ok_or_else(|| malformed("not an HTTP/1.0 or HTTP/1.1 status line"))?;
    let rest = rest
        .strip_prefix(b" ")
        .ok_or_else(|| malformed("no status after the version"))?;
    let code = rest.get(..3).filter(|c| c.iter().all(u8::is_ascii_digit));
    let after = rest.get(3..).unwrap_or_default();
    match code {
        Some(code) if after.is_empty() || after.starts_with(b" ") => {
            let status = code.iter().fold(0_u16, |n, d| n * 10 + u16::from(d - b'0'));
            if status < 100 {
                return Err(malformed("status below 100"));
            }
            Ok(status)
        }
        _ => Err(malformed("bad status code")),
    }
}

/// RFC 9110 `token`.
fn is_token(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
}

fn header_line(line: &[u8]) -> Result<(String, String), HttpError> {
    if line.first().is_some_and(|b| *b == b' ' || *b == b'\t') {
        return Err(malformed("a folded header line"));
    }
    let colon = line
        .iter()
        .position(|b| *b == b':')
        .ok_or_else(|| malformed("a header line without a colon"))?;
    let (name, value) = (&line[..colon], &line[colon + 1..]);
    if !is_token(name) {
        return Err(malformed("a header name that is not a token"));
    }
    let value = value.trim_ascii();
    // latin-1: every byte is the character of the same number
    Ok((
        name.iter().map(|b| char::from(*b)).collect(),
        value.iter().map(|b| char::from(*b)).collect(),
    ))
}

fn read_headers(reader: &mut impl BufRead) -> Result<Vec<(String, String)>, HttpError> {
    let mut headers = Vec::new();
    loop {
        let line = read_line(reader)?.ok_or_else(|| malformed("closed in the headers"))?;
        if line.is_empty() {
            return Ok(headers);
        }
        if headers.len() == MAX_HEADERS {
            return Err(HttpError::new("got more than 100 headers"));
        }
        no_bare_cr(&line)?;
        headers.push(header_line(&line)?);
    }
}

/// The status and headers of the response (a `100 Continue` before it is skipped).
pub(super) fn read(reader: &mut impl BufRead) -> Result<Head, HttpError> {
    for _ in 0..=MAX_CONTINUE {
        let line = read_line(reader)?
            .ok_or_else(|| HttpError::new("connection closed without a response"))?;
        no_bare_cr(&line)?;
        let status = status_line(&line)?;
        let headers = read_headers(reader)?;
        if status != 100 {
            return Ok(Head { status, headers });
        }
    }
    Err(malformed("too many 100 Continue"))
}

fn values<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .collect()
}

/// How the body of a `200` ends: `chunked` (the only transfer coding accepted, and not together with a length), a
/// `Content-Length` of digits only (repeated only with the same number), else the close of the connection.
pub(super) fn framing(headers: &[(String, String)]) -> Result<Framing, HttpError> {
    let codings = values(headers, "transfer-encoding");
    let lengths = values(headers, "content-length");
    if !codings.is_empty() {
        if !lengths.is_empty() {
            return Err(malformed("both Transfer-Encoding and Content-Length"));
        }
        return if codings.len() == 1 && codings[0].eq_ignore_ascii_case("chunked") {
            Ok(Framing::Chunked)
        } else {
            Err(malformed("a transfer coding other than chunked"))
        };
    }
    let Some(first) = lengths.first() else {
        return Ok(Framing::UntilClose);
    };
    if lengths.iter().any(|l| l != first) {
        return Err(malformed("conflicting Content-Length headers"));
    }
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed("a Content-Length that is not a number"));
    }
    // more digits than a u64 holds: far past any limit, and the limit decides
    Ok(Framing::Length(first.parse().unwrap_or(u64::MAX)))
}
