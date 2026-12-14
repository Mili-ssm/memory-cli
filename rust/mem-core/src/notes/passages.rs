//! `mem passages`: the windows of a literature note's local source text that best match a query
//! (`commands/read.py` `source_text` and `passages`). Which file is the source, how the text is cut into windows,
//! and how they are scored and ordered.

mod rank;
mod source;
#[cfg(test)]
mod tests;

pub use rank::{Found, Window, passages};
pub use source::{Source, literature_rels, source_text};

/// A filesystem answer Python would raise on (an unreadable folder or file): the caller leaves the call to Python.
#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;
