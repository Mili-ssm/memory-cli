//! Reading a body under a byte limit (`research/web.py` `_body` and `_read`): at most `limit` bytes, or `limit + 1` to
//! tell "exactly the limit" from "past it" under [`Over::Fail`]. Reading stops at the cap, so a hostile
//! `Content-Length` or chunk size costs nothing: memory grows with the bytes that arrived, never with a number the
//! server wrote.

use std::io::{BufRead, Read};

use super::head::{self, Framing};
use super::{HttpError, Over};

/// Python's `read1(min(65536, ...))`.
const STEP: usize = 65536;
/// Bytes of one chunk-size line (size and extensions); the size is at most 16 digits.
const MAX_CHUNK_LINE: usize = 4096;
/// Trailer lines read after the last chunk (each at most `head::MAX_LINE`).
const MAX_TRAILERS: usize = 100;

/// A body being collected up to `cap` bytes.
struct Body {
    bytes: Vec<u8>,
    cap: usize,
}

impl Body {
    const fn room(&self) -> usize {
        self.cap - self.bytes.len()
    }

    /// Reads up to `want` bytes (at most the room left) from the reader, in steps; the count read before the stream
    /// ended or the want was met.
    fn fill(&mut self, reader: &mut impl Read, want: u64) -> Result<u64, HttpError> {
        let mut got = 0_u64;
        while got < want && self.room() > 0 {
            let step = usize::try_from(want - got)
                .unwrap_or(usize::MAX)
                .min(self.room())
                .min(STEP);
            let start = self.bytes.len();
            if self.bytes.capacity() - start < step {
                // double, but never past the cap: the buffer is never bigger than the limit asks
                self.bytes.reserve_exact(start.max(STEP).min(self.room()));
            }
            self.bytes.resize(start + step, 0);
            let count = reader
                .read(&mut self.bytes[start..])
                .map_err(|e| HttpError::from_io(&e));
            let count = match count {
                Ok(count) => count,
                Err(e) => {
                    self.bytes.truncate(start);
                    return Err(e);
                }
            };
            self.bytes.truncate(start + count);
            if count == 0 {
                break;
            }
            got += count as u64;
        }
        Ok(got)
    }
}

fn short() -> HttpError {
    HttpError::new("connection closed before the whole body arrived")
}

fn length(reader: &mut impl BufRead, body: &mut Body, size: u64) -> Result<(), HttpError> {
    let got = body.fill(reader, size)?;
    if got < size && body.room() > 0 {
        return Err(short());
    }
    Ok(())
}

/// `1a2b` or `1a2b;extension`: hexadecimal digits only, at most 16 (no sign, no `0x`, no overflow).
fn chunk_size(line: &[u8]) -> Result<u64, HttpError> {
    let digits = line
        .split(|b| *b == b';')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    if digits.is_empty() || digits.len() > 16 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return Err(HttpError::new("malformed response: bad chunk size"));
    }
    let text = std::str::from_utf8(digits).expect("hex digits are ASCII");
    Ok(u64::from_str_radix(text, 16).expect("at most 16 hex digits fit a u64"))
}

/// The lines after the last chunk, up to the empty one, ignored; more than [`MAX_TRAILERS`] is refused.
fn trailers(reader: &mut impl BufRead) -> Result<(), HttpError> {
    for _ in 0..=MAX_TRAILERS {
        if head::read_line(reader)?.ok_or_else(short)?.is_empty() {
            return Ok(());
        }
    }
    Err(HttpError::new("got more than 100 trailer lines"))
}

fn chunked(reader: &mut impl BufRead, body: &mut Body) -> Result<(), HttpError> {
    loop {
        let line = head::read_line_max(reader, MAX_CHUNK_LINE)?.ok_or_else(short)?;
        let size = chunk_size(&line)?;
        if size == 0 {
            return trailers(reader);
        }
        let got = body.fill(reader, size)?;
        if got < size {
            if body.room() == 0 {
                return Ok(());
            }
            return Err(short());
        }
        let end = head::read_line(reader)?.ok_or_else(short)?;
        if !end.is_empty() {
            return Err(HttpError::new(
                "malformed response: no line break after a chunk",
            ));
        }
    }
}

/// The body of a response of the given framing, under `limit` bytes. Returns early, without reading the rest, once
/// the cap is reached.
pub(super) fn read(
    reader: &mut impl BufRead,
    framing: Framing,
    limit: usize,
    over: Over,
) -> Result<Vec<u8>, HttpError> {
    let cap = limit.saturating_add(usize::from(over == Over::Fail));
    let mut body = Body {
        bytes: Vec::new(),
        cap,
    };
    match framing {
        Framing::Length(size) => length(reader, &mut body, size)?,
        Framing::Chunked => chunked(reader, &mut body)?,
        Framing::UntilClose => {
            body.fill(reader, u64::MAX)?;
        }
    }
    if body.bytes.len() > limit {
        return Err(HttpError::new(format!(
            "response larger than {} MB",
            limit / (1024 * 1024)
        )));
    }
    Ok(body.bytes)
}
