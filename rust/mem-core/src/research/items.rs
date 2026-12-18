//! The items of the web prompt and the web session's reply (`item_ids`, `item_key`, `parse_web_reply`).

use super::gate::Cleared;
use crate::py;
use crate::py::json::value::{Beyond, PyValue, parse_value};

/// The item key of the question; a note's key is its handle.
pub const QUESTION: &str = "(question)";

/// What goes to the web: the question, then claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Question { text: Cleared },
    Claim { handle: String, text: Cleared },
}

impl Item {
    /// `item_key`.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Item::Question { .. } => QUESTION,
            Item::Claim { handle, .. } => handle,
        }
    }

    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Item::Question { text } | Item::Claim { text, .. } => text.as_str(),
        }
    }
}

/// `item_ids`: `q` for the question, `c1`, `c2`... for the claims, in order. A second question replaces the first
/// under the same id, as a Python dict does.
#[must_use]
pub fn item_ids(items: &[Item]) -> Vec<(String, Item)> {
    let mut ids: Vec<(String, Item)> = Vec::new();
    let mut claims = 0;
    for item in items {
        let id = match item {
            Item::Question { .. } => "q".to_owned(),
            Item::Claim { .. } => {
                claims += 1;
                format!("c{claims}")
            }
        };
        match ids.iter_mut().find(|(known, _)| *known == id) {
            Some(slot) => slot.1 = item.clone(),
            None => ids.push((id, item.clone())),
        }
    }
    ids
}

/// The body of the first code fence (`_FENCE`: three backticks, letters, blanks, a line feed, the lazy body, three
/// backticks), if any.
fn fence_body(text: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(found) = text[from..].find("```") {
        let open = from + found;
        let after = &text[open + 3..];
        let rest = after.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let rest = rest.trim_start_matches([' ', '\t']);
        if let Some(body) = rest.strip_prefix('\n')
            && let Some(end) = body.find("```")
        {
            return Some(&body[..end]);
        }
        from = open + 1;
    }
    None
}

/// What the web session's final reply was.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum WebReply {
    /// A JSON list (a code fence tolerated): the rows to check.
    Rows(Vec<PyValue>),
    /// Anything else: no web results.
    NoRows,
    /// JSON that Python reads and the value model cannot hold (a lone surrogate, an integer past 128 bits, nesting
    /// too deep): the reply cannot be judged, so it is neither "no results" nor usable.
    Unreadable(Beyond),
}

/// `parse_web_reply`.
pub fn parse_web_reply(text: &str) -> WebReply {
    let text = py::strip(text);
    let text = fence_body(text).map_or(text, py::strip);
    match parse_value(text) {
        Ok(Some(PyValue::List(rows))) => WebReply::Rows(rows),
        Ok(_) => WebReply::NoRows,
        Err(beyond) => WebReply::Unreadable(beyond),
    }
}
