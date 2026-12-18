//! `web.html_text`: the text of a page that a reader sees (the `_Text` parser of `memory_cli/research/web.py`).

use super::markup::Attribute;
use super::open_elements::{NameStack, OpenElements};
use super::parser::{Handler, parse};

/// Elements that start a line of their own, at their start and at their end.
const BLOCK: &[&str] = &[
    "p",
    "div",
    "br",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "tr",
    "td",
    "th",
    "table",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "section",
    "article",
    "header",
    "footer",
    "pre",
    "blockquote",
    "title",
    "body",
    "head",
];
/// Elements with no content and no end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
/// Elements whose content is never text.
const SKIP: &[&str] = &["script", "style", "template", "noscript"];
/// Page furniture, dropped with `drop_chrome`; a `header` inside `article` or `main` is part of the text.
const CHROME: &[&str] = &[
    "nav", "header", "footer", "aside", "svg", "title", "select", "button", "option",
];
const MAIN: &[&str] = &["article", "main"];

/// The start tags that imply the end of an open `<p>`: every block element but a few, and some others.
fn closes_paragraph(tag: &str) -> bool {
    (BLOCK.contains(&tag) && !matches!(tag, "br" | "title" | "body" | "head"))
        || matches!(
            tag,
            "dl" | "dt" | "dd" | "hr" | "form" | "aside" | "nav" | "main"
        )
}

fn is_section(tag: &str) -> bool {
    matches!(tag, "thead" | "tbody" | "tfoot")
}

/// Whether the start tag `tag` implies the end of the open element `open` (`_CLOSES_ON`).
fn implies_end(open: &str, tag: &str) -> bool {
    match open {
        "p" => closes_paragraph(tag),
        "li" => tag == "li",
        "dt" | "dd" => matches!(tag, "dt" | "dd"),
        "tr" => tag == "tr" || is_section(tag),
        "td" | "th" => matches!(tag, "td" | "th" | "tr") || is_section(tag),
        "option" => matches!(tag, "option" | "optgroup"),
        "optgroup" => tag == "optgroup",
        "thead" | "tbody" | "tfoot" => is_section(tag),
        _ => false,
    }
}

/// Whether `attributes` hide their element: `hidden`, `aria-hidden="true"`, `display:none` or `visibility:hidden`.
fn hides(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let value = attribute.value.as_deref().unwrap_or("");
        match attribute.name.as_str() {
            "hidden" => true,
            "aria-hidden" => crate::py::strip(value).to_lowercase() == "true",
            "style" => {
                let style: String = value
                    .to_lowercase()
                    .chars()
                    .filter(|c| !crate::py::is_space(*c))
                    .collect();
                style.contains("display:none") || style.contains("visibility:hidden")
            }
            _ => false,
        }
    })
}

/// `re.sub(r"\s+", " ", text)`.
fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if crate::py::is_space(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

#[derive(Default)]
struct Visible {
    drop_chrome: bool,
    /// Open page-furniture elements (only with `drop_chrome`).
    chrome: NameStack,
    /// Open `article` and `main` elements.
    main: usize,
    parts: String,
    skip: usize,
    open: OpenElements,
    /// An open `script` or `style` and the length of the text it holds: the data after its start tag, which is the end
    /// of the document, as the raw text is never read as markup.
    raw_tag: Option<String>,
    raw_len: usize,
}

impl Visible {
    fn open_chrome(&mut self, tag: &str) {
        if !self.drop_chrome {
            return;
        }
        self.main += usize::from(MAIN.contains(&tag));
        if CHROME.contains(&tag) && !(tag == "header" && self.main > 0) {
            self.chrome.push(tag);
        }
    }

    fn close_chrome(&mut self, tag: &str) {
        if !self.drop_chrome {
            return;
        }
        self.main = self.main.saturating_sub(usize::from(MAIN.contains(&tag)));
        self.chrome.close(tag);
    }
}

impl Handler for Visible {
    fn start_tag(&mut self, tag: &str, attributes: Vec<Attribute>) {
        if matches!(tag, "script" | "style") {
            self.raw_tag = Some(tag.to_owned());
            self.raw_len = 0;
        }
        self.open.close_implied(tag, implies_end);
        self.open_chrome(tag);
        if SKIP.contains(&tag) {
            self.skip += 1;
        } else if BLOCK.contains(&tag) {
            self.parts.push('\n');
        }
        if !VOID.contains(&tag) {
            self.open.push(tag, hides(&attributes));
        }
    }

    fn end_tag(&mut self, tag: &str) {
        if self.raw_tag.as_deref() == Some(tag) {
            self.raw_tag = None;
        }
        self.close_chrome(tag);
        if SKIP.contains(&tag) {
            self.skip = self.skip.saturating_sub(1);
        } else if BLOCK.contains(&tag) {
            self.parts.push('\n');
        }
        self.open.close(tag);
    }

    fn data(&mut self, data: &str) {
        if self.raw_tag.is_some() {
            self.raw_len += data.len();
        }
        if self.skip == 0 && !self.open.hides() && self.chrome.is_empty() {
            if self.open.in_preformatted() {
                self.parts.push_str(data);
            } else {
                self.parts.push_str(&collapse_spaces(data));
            }
        }
    }
}

/// Where `<` and then a letter or `/` first appear, ignoring case (`[a-z/]` with `re.IGNORECASE` also reads `İ`, `ı`,
/// `ſ` and the Kelvin sign as letters).
fn markup_start(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let letter = |next: &char| {
            next.is_ascii_alphabetic()
                || matches!(next, '/' | '\u{130}' | '\u{131}' | '\u{17f}' | '\u{212a}')
        };
        if c == '<' && chars.peek().is_some_and(|(_, next)| letter(next)) {
            return Some(at);
        }
    }
    None
}

/// The text a reader of `markup` sees: no `script`, `style`, `template` or `noscript`, nothing hidden, one line per
/// block element and each text run's whitespace collapsed; `drop_chrome` also drops the page furniture.
///
/// A `script` or `style` that never closes holds the rest of the page as raw text: the page resumes at the first
/// thing in it that looks like a tag (a known limit of the Python code, kept).
///
/// Python resumes by recursion and fails with `RecursionError` past about a thousand such elements; this loop has no
/// limit and reads each byte of the page a bounded number of times: it resumes at an offset, and it tells the next
/// parse which raw text elements have no end tag in what is left, so none searches the rest again.
/// `html_text(markup, drop_chrome=...)`: the text a reader of the page sees; `drop_chrome` also drops the page
/// furniture (the stored source text asks for it, the research quote check does not).
#[must_use]
pub fn html_text(markup: &str, drop_chrome: bool) -> String {
    let mut out = String::new();
    let mut from = 0;
    let mut unclosed: Vec<String> = Vec::new();
    loop {
        let mut visible = Visible {
            drop_chrome,
            ..Visible::default()
        };
        parse(&markup[from..], &mut visible, &unclosed);
        out.push_str(&visible.parts);
        let Some(tag) = visible.raw_tag else {
            return out;
        };
        let raw_from = markup.len() - visible.raw_len;
        let Some(at) = markup_start(&markup[raw_from..]) else {
            return out;
        };
        if !unclosed.contains(&tag) {
            unclosed.push(tag);
        }
        from = raw_from + at;
    }
}
