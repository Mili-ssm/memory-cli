//! Reduce a session transcript to a compact extract (`extract`, `_Window` and `_Scan` of `capture/extract.py`).
//!
//! The transcript is read line by line and the extract is bounded while reading. By default the newest lines are
//! kept and the oldest left out. With `forward` the window starts at `since_line` and stops before the first line
//! that would overflow it (`more` is then true); a first line larger than the budget is kept, so every call
//! advances, and an unterminated last line is left for the next call. Lines up to `since_line` are parsed only to
//! know the tool names and failures a result refers to.
//!
//! Python's module globals `last_skipped` and `last_more` are fields of [`Extract`].

use super::lines::Lines;
use super::{LineError, Tools, claude, codex};
use crate::py::json::value::{PyValue, parse_value_state};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

pub const EXTRACT_LIMIT: usize = 80_000;
pub const MARKER: &str = "[...] earlier lines left out";
const CLAUDE_MARKS: [&str; 2] = ["tool_use", "tool_result"];

/// What one pass over a transcript reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extract {
    /// The kept lines, `[n] <event>` each, behind the marker when older ones were left out.
    pub text: String,
    /// The number of the last line read (1-based); `since_line` when none was.
    pub last: usize,
    /// Lines that could not be processed (not counting those that are not JSON).
    pub skipped: usize,
    /// Forward mode: lines remain after the window.
    pub more: bool,
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// The length of the kept line `[n] <event>`.
fn line_len(n: usize, event: &str) -> usize {
    n.to_string().len() + 3 + chars(event)
}

/// The kept lines of an extract, bounded to the budget.
struct Window {
    forward: bool,
    budget: i64,
    lines: VecDeque<String>,
    size: i64,
    left_out: bool,
}

impl Window {
    fn new(forward: bool, limit: usize) -> Self {
        let marker = i64::try_from(chars(MARKER)).unwrap_or(i64::MAX);
        Self {
            forward,
            budget: i64::try_from(limit).unwrap_or(i64::MAX) - marker - 1,
            lines: VecDeque::new(),
            size: 0,
            left_out: false,
        }
    }

    fn overflows(&self, n: usize, events: &[String]) -> bool {
        if !self.forward || self.lines.is_empty() {
            return false;
        }
        let add: usize = events.iter().map(|e| line_len(n, e) + 1).sum();
        self.size + i64::try_from(add).unwrap_or(i64::MAX) > self.budget
    }

    fn add(&mut self, n: usize, events: &[String]) {
        for event in events {
            let line = format!("[{n}] {event}");
            self.size += i64::try_from(chars(&line) + 1).unwrap_or(i64::MAX);
            self.lines.push_back(line);
            while !self.forward && self.size > self.budget {
                let Some(old) = self.lines.pop_front() else {
                    break;
                };
                self.size -= i64::try_from(chars(&old) + 1).unwrap_or(i64::MAX);
                self.left_out = true;
            }
        }
    }

    fn text(mut self) -> String {
        if self.left_out {
            self.lines.push_front(MARKER.to_owned());
        }
        Vec::from(self.lines).join("\n")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decoder {
    Claude,
    Codex,
}

/// Why a line gave no events: not JSON (ordinary), or something Python raises for (counted).
enum Failed {
    NotJson,
    Counted,
}

struct Scan {
    forward: bool,
    window: Window,
    tools: Tools,
    last: usize,
    skipped: usize,
    more: bool,
    decoder: Decoder,
}

impl Scan {
    fn new(since_line: usize, forward: bool, limit: usize) -> Self {
        Self {
            forward,
            window: Window::new(forward, limit),
            tools: Tools::default(),
            last: since_line,
            skipped: 0,
            more: false,
            decoder: Decoder::Claude,
        }
    }

    /// Pick the decoder once per file from its first line: a Codex rollout or a Claude transcript.
    fn choose(&mut self, first_line: &str) {
        if codex::is_rollout(first_line) {
            self.decoder = Decoder::Codex;
        }
    }

    fn decode(&mut self, raw: &str) -> Result<Vec<String>, Failed> {
        let entry = match parse_value_state(raw) {
            Ok(Some(entry)) => entry,
            Ok(None) => return Err(Failed::NotJson),
            Err(_) => return Err(Failed::Counted),
        };
        if !matches!(entry, PyValue::Dict(_)) {
            return Ok(Vec::new());
        }
        let events: Result<Vec<String>, LineError> = match self.decoder {
            Decoder::Claude => claude::events(&entry, &mut self.tools),
            Decoder::Codex => codex::events(&entry, &mut self.tools),
        };
        events.map_err(|LineError| Failed::Counted)
    }

    /// Learn tool names and failure state from a line before the window; nothing else matters.
    fn prime(&mut self, raw: &str) {
        let marks: &[&str] = match self.decoder {
            Decoder::Claude => &CLAUDE_MARKS,
            Decoder::Codex => &codex::PRIME_MARKS,
        };
        if marks.iter().any(|mark| raw.contains(mark)) {
            let _ = self.decode(raw); // not counted: the earlier window already reported it
        }
    }

    /// Take line `n` into the window; false when the window is done.
    fn read(&mut self, n: usize, raw: &str) -> bool {
        if self.forward && !raw.ends_with('\n') {
            return false; // a line still being written is read once it is finished
        }
        self.last = n;
        let events = match self.decode(raw) {
            Ok(events) => events,
            Err(Failed::NotJson) => return true,
            Err(Failed::Counted) => {
                self.skipped += 1;
                return true;
            }
        };
        if self.window.overflows(n, &events) {
            self.last = n - 1;
            self.more = true;
            return false;
        }
        self.window.add(n, &events);
        true
    }
}

/// `extract` with the standard budget ([`EXTRACT_LIMIT`]).
///
/// # Errors
/// The reader's error.
pub fn extract<R: BufRead>(input: R, since_line: usize, forward: bool) -> io::Result<Extract> {
    extract_limited(input, since_line, forward, EXTRACT_LIMIT)
}

/// [`extract`] of a file; Python's `open` error is the one returned.
///
/// # Errors
/// The file cannot be opened or read.
pub fn extract_path(path: &Path, since_line: usize, forward: bool) -> io::Result<Extract> {
    extract(
        BufReader::new(std::fs::File::open(path)?),
        since_line,
        forward,
    )
}

/// [`extract`] with the budget as a parameter (Python reads the module constant).
///
/// # Errors
/// The reader's error.
pub fn extract_limited<R: BufRead>(
    input: R,
    since_line: usize,
    forward: bool,
    limit: usize,
) -> io::Result<Extract> {
    let mut scan = Scan::new(since_line, forward, limit);
    let mut lines = Lines::new(input);
    let mut n = 0;
    while let Some(line) = lines.next_line()? {
        n += 1;
        if n == 1 {
            scan.choose(&line.text);
        }
        if n <= since_line {
            scan.prime(&line.text);
        } else if !scan.read(n, &line.text) {
            break;
        }
    }
    Ok(Extract {
        text: scan.window.text(),
        last: scan.last,
        skipped: scan.skipped,
        more: scan.more,
    })
}

#[cfg(test)]
mod tests {
    use super::extract;

    #[test]
    fn a_lone_surrogate_reads_as_one_replacement_character() {
        let data = br#"{"type":"user","message":{"content":"a\ud83db"}}"#;
        let got = extract(&data[..], 0, false).expect("a slice reads");
        assert_eq!(got.text, "[1] OWNER: a\u{fffd}b");
    }

    #[test]
    fn a_line_nested_past_the_reader_bound_is_counted_as_skipped() {
        // Python 3.12 reads such a line; this port refuses it, so nothing of it reaches the model
        let mut data = "[".repeat(3000).into_bytes();
        data.extend("]".repeat(3000).bytes());
        let got = extract(&data[..], 0, false).expect("a slice reads");
        assert_eq!((got.text.as_str(), got.skipped), ("", 1));
    }
}
