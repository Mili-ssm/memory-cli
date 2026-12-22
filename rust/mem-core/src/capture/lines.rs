//! A transcript read line by line as Python's text mode reads it: a line ends at `\n`, `\r\n` or a lone `\r`, and
//! the terminator reads as `\n`; invalid UTF-8 reads as U+FFFD (`errors="replace"`); U+2028 does not end a line.
//! Only one line is held at a time, because transcripts reach hundreds of megabytes.

use std::collections::VecDeque;
use std::io::{self, BufRead};

/// One line as Python's iteration gives it: its text, with `\n` when a terminator ended it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub terminated: bool,
}

/// The lines of a reader.
pub struct Lines<R> {
    reader: R,
    queued: VecDeque<Line>,
}

impl<R: BufRead> Lines<R> {
    #[must_use]
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            queued: VecDeque::new(),
        }
    }

    /// The next line, `Ok(None)` at the end.
    ///
    /// # Errors
    /// The reader's error.
    pub fn next_line(&mut self) -> io::Result<Option<Line>> {
        if let Some(line) = self.queued.pop_front() {
            return Ok(Some(line));
        }
        let mut chunk = Vec::new();
        if self.reader.read_until(b'\n', &mut chunk)? == 0 {
            return Ok(None);
        }
        self.split(&chunk);
        Ok(self.queued.pop_front())
    }

    /// A chunk ends at its first `\n` (or the end of the input); a `\r` inside it ends a line too.
    fn split(&mut self, chunk: &[u8]) {
        let (mut start, mut at) = (0, 0);
        while at < chunk.len() {
            match chunk[at] {
                b'\r' => {
                    self.push(&chunk[start..at], true);
                    if chunk.get(at + 1) == Some(&b'\n') {
                        at += 1;
                    }
                    start = at + 1;
                }
                b'\n' => {
                    self.push(&chunk[start..at], true);
                    start = at + 1;
                }
                _ => {}
            }
            at += 1;
        }
        if start < chunk.len() {
            self.push(&chunk[start..], false);
        }
    }

    fn push(&mut self, bytes: &[u8], terminated: bool) {
        let mut text = String::from_utf8_lossy(bytes).into_owned();
        if terminated {
            text.push('\n');
        }
        self.queued.push_back(Line { text, terminated });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8]) -> Vec<(String, bool)> {
        let mut lines = Lines::new(bytes);
        let mut out = Vec::new();
        while let Some(line) = lines.next_line().expect("a slice reads") {
            out.push((line.text, line.terminated));
        }
        out
    }

    #[test]
    fn terminators_read_as_one_newline() {
        let got = read(b"a\r\nb\rc\nd");
        assert_eq!(
            got,
            [("a\n", true), ("b\n", true), ("c\n", true), ("d", false)]
                .map(|(t, b)| (t.to_owned(), b))
        );
    }

    #[test]
    fn a_final_lone_cr_ends_a_line_and_u2028_does_not() {
        assert_eq!(read(b"x\r"), [("x\n".to_owned(), true)]);
        assert_eq!(
            read("a\u{2028}b\n".as_bytes()),
            [("a\u{2028}b\n".to_owned(), true)]
        );
        assert_eq!(read(b"").len(), 0);
        assert_eq!(
            read(b"\n\n"),
            [("\n".to_owned(), true), ("\n".to_owned(), true)]
        );
    }

    #[test]
    fn invalid_bytes_read_as_replacement() {
        assert_eq!(
            read(b"a\xffb\xe2\x82\n"),
            [("a\u{fffd}b\u{fffd}\n".to_owned(), true)]
        );
    }
}
