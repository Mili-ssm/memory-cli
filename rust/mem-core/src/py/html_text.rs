//! HTML bytes to the text of a source, as `html_to_text` of `memory_cli/commands/sources.py` gives it on top of
//! `html_text(markup, drop_chrome=True)` of `memory_cli/research/web.py`, which is a `html.parser.HTMLParser`
//! subclass. Functional parity (owner ruling 2026-12-16), with Python 3.12 as the reference where versions differ:
//!
//! - `charset`: the encoding from a `<meta>` in the first 4,096 bytes through Python's codec names, else UTF-8, and
//!   latin-1 when decoding fails or the name is not a Python codec;
//! - `parser`, `markup`: the tokenizer, a hand port of `html.parser` (not an HTML5 parser: broken markup is read as
//!   Python reads it);
//! - `unescape` and `data/`: `html.unescape` over Python's entity table (generated, see `data.rs`);
//! - `visible`: the `_Text` rules (block, skipped, chrome and hidden elements, optional end tags, preformatted text).
//!
//! The known differences from Python 3.15 and from the codecs this port does not decode are in the tests table
//! (`tests/html_text_corpus.rs`, `tests/fixtures/html_text/manifest.json`).
//!
//! Another known difference: Python raises `RecursionError` on a page with about a thousand unclosed `script` or
//! `style` elements (it resumes after each by recursion); this port gives their text, in time linear in the page. Where
//! Python's own scanning is quadratic (`"<span>" * n + "</b>" * n`), this port is linear too.

mod charset;
mod data;
mod markup;
mod open_elements;
mod parser;
mod unescape;
mod visible;

#[cfg(test)]
mod tests;

pub use charset::{UnsupportedCharset, decode_replacing};
pub use visible::html_text;

/// The plain text of an HTML document: no script, style or page chrome, one line per block, spaces collapsed, a
/// single final newline.
///
/// # Errors
///
/// [`UnsupportedCharset`] when the page names a charset Python decodes but this port does not.
pub fn html_to_text(data: &[u8]) -> Result<String, UnsupportedCharset> {
    let markup = charset::decode_page(data)?;
    let text = visible::html_text(&markup, true);
    let lines: Vec<String> = text.split('\n').map(crate::py::squash).collect();
    Ok(collapse_blank_lines(&lines.join("\n")))
}

/// `re.sub(r"\n{3,}", "\n\n", text).strip() + "\n"`.
fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newlines = 0;
    for c in text.chars() {
        if c == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(c);
            }
        } else {
            newlines = 0;
            out.push(c);
        }
    }
    let mut stripped = crate::py::strip(&out).to_owned();
    stripped.push('\n');
    stripped
}
