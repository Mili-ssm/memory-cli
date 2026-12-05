//! The YAML frontmatter block of a record: the Rust twin of `memory_cli/core/frontmatter.py`.
//!
//! A block opens with a `---` line on the first line (after an optional BOM) and closes with the first later
//! `---` line, trailing spaces and tabs allowed. LF and CRLF endings are accepted, and so is a closing fence with
//! no newline after it. `split` borrows every piece from the text, so `bom + "---" + eol + inner + close + body`
//! is the input byte for byte.

const BOM: &str = "\u{feff}";
const FENCE: &str = "---";

/// The pieces of a record text with a frontmatter block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts<'a> {
    /// `""` or the byte order mark.
    pub bom: &'a str,
    /// The line ending of the opening fence: `"\n"` or `"\r\n"`.
    pub eol: &'a str,
    /// The lines between the fences as stored, each with its line ending; `""` for an empty block.
    pub inner: &'a str,
    /// The closing fence line as stored, with trailing spaces and line ending.
    pub close: &'a str,
    /// Everything after the closing fence line, as stored.
    pub body: &'a str,
}

impl Parts<'_> {
    /// The block's text with LF endings, each line ending kept.
    #[must_use]
    pub fn head(&self) -> String {
        self.inner.replace("\r\n", "\n")
    }

    /// Offset in the split text (in bytes) where the body starts.
    #[must_use]
    pub fn end(&self) -> usize {
        self.bom.len() + FENCE.len() + self.eol.len() + self.inner.len() + self.close.len()
    }

    /// 1-based line where the body starts.
    #[must_use]
    pub fn body_line(&self) -> usize {
        3 + self.inner.matches('\n').count()
    }
}

/// The line ending at the start of `rest`, if any.
fn line_ending(rest: &str) -> Option<&str> {
    if rest.starts_with("\r\n") {
        Some("\r\n")
    } else if rest.starts_with('\n') {
        Some("\n")
    } else {
        None
    }
}

/// The length of a closing fence line at the start of `line_start`, or `None` when the line is not one.
fn closing_fence_len(line_start: &str) -> Option<usize> {
    let after_fence = line_start.strip_prefix(FENCE)?;
    let rest = after_fence.trim_start_matches([' ', '\t']);
    let spaces = after_fence.len() - rest.len();
    if rest.is_empty() {
        Some(FENCE.len() + spaces)
    } else {
        line_ending(rest).map(|eol| FENCE.len() + spaces + eol.len())
    }
}

/// The frontmatter block at the start of `text`, or `None` when there is none.
#[must_use]
pub fn split(text: &str) -> Option<Parts<'_>> {
    let (bom, rest) = match text.strip_prefix(BOM) {
        Some(rest) => (&text[..BOM.len()], rest),
        None => ("", text),
    };
    let after_fence = rest.strip_prefix(FENCE)?;
    let eol = line_ending(after_fence)?;
    let inner_start = bom.len() + FENCE.len() + eol.len();
    let mut at = inner_start;
    loop {
        let line = &text[at..];
        if let Some(close_len) = closing_fence_len(line) {
            let close_end = at + close_len;
            return Some(Parts {
                bom,
                eol,
                inner: &text[inner_start..at],
                close: &text[at..close_end],
                body: &text[close_end..],
            });
        }
        // An inner line must end with a newline; a text that stops before any closing fence has no block.
        at += line.find('\n')? + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Parts, split};

    const HEAD: &str = "part_of: \"x\"\nsuperseded_by: y";

    fn text(bom: &str, eol: &str, close: &str, body: &str) -> String {
        format!("{bom}---{eol}{}{eol}{close}{body}", HEAD.replace('\n', eol))
    }

    #[test]
    fn every_valid_shape_round_trips_and_keeps_its_pieces() {
        let cases = [
            ("", "\n", "---\n", "body\n"),
            ("", "\r\n", "---\r\n", "body\r\n"),
            ("\u{feff}", "\n", "---\n", "body\n"),
            ("\u{feff}", "\r\n", "---\r\n", "body\r\n"),
            ("", "\n", "---", ""),
            ("", "\n", "---  \n", "body\n"),
            ("", "\n", "---\t\n", "body\n"),
            ("", "\n", "---\n", "body\n---\nmore\n"),
        ];
        for (bom, eol, close, body) in cases {
            let full = text(bom, eol, close, body);
            let parts = split(&full).unwrap_or_else(|| panic!("no block in {full:?}"));
            assert_eq!(parts.bom, bom);
            assert_eq!(parts.eol, eol);
            assert_eq!(parts.close, close);
            assert_eq!(parts.body, body);
            assert_eq!(parts.head(), format!("{HEAD}\n"));
            assert_eq!(&full[parts.end()..], body);
            let rebuilt = format!(
                "{}---{}{}{}{}",
                parts.bom, parts.eol, parts.inner, parts.close, parts.body
            );
            assert_eq!(rebuilt, full);
        }
    }

    #[test]
    fn an_empty_block_has_no_inner_lines() {
        let parts = split("---\n---\nbody\n").expect("block");
        assert_eq!(parts.inner, "");
        assert_eq!(parts.body_line(), 3);
        assert_eq!(split("---\n---").map(|p: Parts| p.body), Some(""));
    }

    #[test]
    fn body_line_counts_the_block_lines() {
        let parts = split("---\na: 1\nb: 2\n---\nbody\n").expect("block");
        assert_eq!(parts.body_line(), 5);
    }

    #[test]
    fn a_text_without_a_block_gives_none() {
        for text in [
            "body\n",
            "",
            "---",
            "--- \n",
            "----\na: 1\n---\n",
            " ---\na: 1\n---\n",
            "---\na: 1\n",
            "---\na: 1\n--- x\n",
            "---\na: 1\n---\r",
            "\n---\na: 1\n---\n",
        ] {
            assert!(split(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn the_first_closing_fence_wins() {
        let parts = split("---\na: 1\n---\nb\n---\n").expect("block");
        assert_eq!(parts.inner, "a: 1\n");
        assert_eq!(parts.body, "b\n---\n");
    }
}
