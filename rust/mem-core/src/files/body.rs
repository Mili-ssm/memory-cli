//! The text of a file or of standard input as Python's note and body readers give it: `note_files._read_text`
//! (UTF-8, no BOM, LF ends) and `common._read_body` (a body that is no empty text and opens with no frontmatter
//! fence, with one line end at the end). Shared by the commands that take `--body-file`.

use crate::files::open_message;
use crate::py::{self, universal_newlines};
use std::path::{Path, PathBuf};

const BOM: char = '\u{feff}';

/// `_read_text` after the read: LF endings (Python's text mode turns a lone CR into LF too) and no BOM.
#[must_use]
pub fn normalized(text: &str) -> String {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    universal_newlines(text)
}

/// The error text of a file that is not UTF-8; `Topics` tells it from the other read failures by it.
pub const NOT_UTF8: &str = "file is not valid UTF-8";

/// `note_files._read_text`: the text of a file, or why it cannot be read.
///
/// # Errors
/// The words Python's `FrontmatterError` carries: the file cannot be read, or is not UTF-8.
pub fn read_text(path: &Path) -> Result<String, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("file cannot be read ({})", open_message(&e)))?;
    let text = String::from_utf8(bytes).map_err(|_| NOT_UTF8.to_owned())?;
    Ok(normalized(&text))
}

/// Why a body gives no text.
pub enum Unread {
    /// Python refuses it, with this message.
    Refused(String),
    /// Only Python can say: the caller cannot vouch for the text.
    Unjudged,
}

/// `Path(source)` as pathlib reads it: no empty name (it is `.`), no doubled or trailing separator, no `.` part.
fn as_pathlib(source: &str) -> PathBuf {
    let path: PathBuf = Path::new(source).components().collect();
    if path.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        path
    }
}

/// `common._read_body`: the text of a file or of standard input with LF ends and one at the end, or why not.
///
/// # Errors
/// [`Unread::Refused`] with Python's message, or [`Unread::Unjudged`] when `stdin` cannot vouch for its text.
pub fn body_text(source: &str, stdin: &dyn Fn() -> Option<String>) -> Result<String, Unread> {
    let text = if source == "-" {
        stdin().ok_or(Unread::Unjudged)?
    } else {
        read_text(&as_pathlib(source))
            .map_err(|why| Unread::Refused(format!("cannot read the body: {why}")))?
    };
    let first = text.split('\n').next().unwrap_or("");
    if py::strip(&text).is_empty() {
        return Err(Unread::Refused("the body is empty".to_owned()));
    }
    if py::strip(first) == "---" {
        return Err(Unread::Refused(
            "the body starts with a frontmatter fence: pass the text after the frontmatter"
                .to_owned(),
        ));
    }
    Ok(if text.ends_with('\n') {
        text
    } else {
        text + "\n"
    })
}
