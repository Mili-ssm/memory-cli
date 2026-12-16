//! `html.parser.HTMLParser` of Python 3.12 (patch 12: the HTML5-style comment, raw text and end tag rules), with
//! `convert_charrefs=True`, fed the whole document once and then closed, as `web.html_text` does.
//!
//! The two passes (`feed`, then `close`) are kept: a start tag or reference the first pass cannot finish is parsed
//! again by the second with the end of input known, and the two differ in what they do with an unfinished tail.
//! Comments, declarations, processing instructions and CDATA sections are skipped (the text handler ignores them).

use super::markup::{
    Attribute, attribute, comment_abrupt_close, comment_close, locate_tag_end, raw_text_end,
    tag_name,
};
use super::unescape::unescape;

/// The callbacks of `_Text`.
pub(super) trait Handler {
    fn start_tag(&mut self, tag: &str, attributes: Vec<Attribute>);
    fn end_tag(&mut self, tag: &str);
    fn data(&mut self, data: &str);
}

/// Elements whose content is raw text: references are not read inside `script` and `style`, and are inside
/// `textarea` and `title`.
const RAW_TEXT: [(&str, bool); 4] = [
    ("script", false),
    ("style", false),
    ("textarea", true),
    ("title", true),
];

/// Feed `document` to `handler` in one piece, then close. The raw text elements in `unclosed` are known to have no end
/// tag in `document`, so they are not searched for one.
pub(super) fn parse(document: &str, handler: &mut impl Handler, unclosed: &[String]) {
    let mut parser = Parser {
        rest: document,
        raw_text: None,
        unclosed,
    };
    parser.goahead(false, handler);
    parser.goahead(true, handler);
}

struct Parser<'a> {
    unclosed: &'a [String],
    /// What no pass has consumed yet (`self.rawdata`).
    rest: &'a str,
    /// The open raw text element and whether references are read in it (`cdata_elem`, `_escapable`).
    raw_text: Option<(&'static str, bool)>,
}

/// How a markup declaration `<!...` ended: its end, or `None` when it is not terminated.
type End = Option<usize>;

fn starts_tag(s: &[u8], at: usize) -> bool {
    s.get(at) == Some(&b'<') && s.get(at + 1).is_some_and(u8::is_ascii_alphabetic)
}

fn is_end_tag_open(s: &[u8], at: usize) -> bool {
    s[at..].starts_with(b"</") && s.get(at + 2).is_some_and(u8::is_ascii_alphabetic)
}

fn find_from(s: &[u8], byte: u8, from: usize) -> Option<usize> {
    s.get(from..)?
        .iter()
        .position(|b| *b == byte)
        .map(|at| from + at)
}

fn find_str(s: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    s.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| from + at)
}

impl Parser<'_> {
    /// `goahead(end)`: handle the data as far as reasonable; `end` forces the rest through as if followed by EOF.
    fn goahead(&mut self, end: bool, handler: &mut impl Handler) {
        let raw = self.rest;
        let s = raw.as_bytes();
        let n = s.len();
        let mut i = 0;
        while i < n {
            let found = match self.raw_text {
                None => find_from(s, b'<', i),
                Some((name, _)) if self.unclosed.iter().any(|open| open == name) => None,
                Some((name, _)) => raw_text_end(s, i, name),
            };
            let j = match (found, self.raw_text) {
                (Some(at), _) => at,
                (None, Some(_)) => break,
                (None, None) if waits_for_more(raw, i) => break,
                (None, None) => n,
            };
            if i < j {
                self.text(&raw[i..j], handler);
            }
            i = j;
            if i == n {
                break;
            }
            // Here `s[i]` is `<`: with references converted the parser only stops at one.
            let next = if starts_tag(s, i) {
                self.parse_start_tag(raw, i, handler)
            } else if s[i..].starts_with(b"</") {
                self.parse_end_tag(raw, i, handler)
            } else if s[i..].starts_with(b"<!--") {
                parse_comment(s, i)
            } else if s[i..].starts_with(b"<?") {
                find_from(s, b'>', i + 2).map(|at| at + 1)
            } else if s[i..].starts_with(b"<!") {
                parse_declaration(s, i)
            } else if i + 1 < n || end {
                handler.data("<");
                Some(i + 1)
            } else {
                break;
            };
            if let Some(at) = next {
                i = at;
                continue;
            }
            if !end {
                break;
            }
            if s[i..].starts_with(b"</") && i + 2 == n {
                handler.data("</");
            }
            i = n;
        }
        if end && i < n {
            self.text(&raw[i..], handler);
            i = n;
        }
        self.rest = &raw[i..];
    }

    fn text(&self, text: &str, handler: &mut impl Handler) {
        if self.raw_text.is_none_or(|(_, escapable)| escapable) {
            handler.data(&unescape(text));
        } else {
            handler.data(text);
        }
    }

    fn parse_start_tag(&mut self, raw: &str, i: usize, handler: &mut impl Handler) -> End {
        let s = raw.as_bytes();
        let end_position = locate_tag_end(s, i + 1);
        if s[end_position - 1] != b'>' {
            return None;
        }
        let (name, mut k) = tag_name(s, i + 1);
        let tag = name.to_lowercase();
        let mut attributes = Vec::new();
        while k < end_position {
            let Some((found, next)) = attribute(s, k) else {
                break;
            };
            attributes.push(Attribute {
                name: found.name.to_lowercase(),
                value: found.value.map(|value| unescape(&value).into_owned()),
            });
            k = next;
        }
        let closing = raw.get(k..end_position).unwrap_or("");
        match crate::py::strip(closing) {
            ">" => {
                handler.start_tag(&tag, attributes);
                if let Some(&raw_text) = RAW_TEXT.iter().find(|(name, _)| *name == tag) {
                    self.raw_text = Some(raw_text);
                }
            }
            "/>" => {
                handler.start_tag(&tag, attributes);
                handler.end_tag(&tag);
            }
            _ => handler.data(&raw[i..end_position]),
        }
        Some(end_position)
    }

    fn parse_end_tag(&mut self, raw: &str, i: usize, handler: &mut impl Handler) -> End {
        let s = raw.as_bytes();
        find_from(s, b'>', i + 2)?;
        if !is_end_tag_open(s, i) {
            // `</>` is ignored; any other `</` opens a bogus comment.
            return if s.get(i + 2) == Some(&b'>') {
                Some(i + 3)
            } else {
                find_from(s, b'>', i + 2).map(|at| at + 1)
            };
        }
        let end_position = locate_tag_end(s, i + 2);
        if s[end_position - 1] != b'>' {
            return None;
        }
        let tag = tag_name(s, i + 2).0.to_lowercase();
        handler.end_tag(&tag);
        self.raw_text = None;
        Some(end_position)
    }
}

/// `parse_comment`: up to `-->` or `--!>`, else an abrupt `<!-->` or `<!--->`.
fn parse_comment(s: &[u8], i: usize) -> End {
    match comment_close(s, i + 4) {
        Some((_, end)) => Some(end),
        None => comment_abrupt_close(s, i + 4),
    }
}

/// `parse_html_declaration`: CDATA sections, doctypes, `<![` blocks and bogus comments end at `]]>` or `>`.
fn parse_declaration(s: &[u8], i: usize) -> End {
    let rest = &s[i..];
    if rest.starts_with(b"<![CDATA[") {
        find_str(s, b"]]>", i + 9).map(|at| at + 3)
    } else if rest
        .get(..9)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"<!doctype"))
    {
        find_from(s, b'>', i + 9).map(|at| at + 1)
    } else if rest.starts_with(b"<![") {
        find_from(s, b'>', i + 3).map(|at| at + 1)
    } else {
        find_from(s, b'>', i + 2).map(|at| at + 1)
    }
}

/// With no `<` left, text that ends in what may be half a reference (an `&` among the last 34 characters with no
/// space or `;` after it) waits for more input: the first pass leaves it, the second flushes it.
fn waits_for_more(raw: &str, from: usize) -> bool {
    let window = raw
        .char_indices()
        .rev()
        .nth(33)
        .map_or(0, |(at, _)| at)
        .max(from);
    raw[window..]
        .rfind('&')
        .is_some_and(|at| !raw[window + at..].contains(['\t', '\n', '\r', '\x0c', ' ', ';']))
}
