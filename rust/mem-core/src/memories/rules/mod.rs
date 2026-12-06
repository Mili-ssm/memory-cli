//! The lessons that load as rules at session start: which ones, in what order, and the text
//! (`memory_cli/memories/rules.py`, `digest/lessons.py` reading, `commands/curate._got_worse`).
//!
//! Pure over lists of memories and a date, except [`start`], which reads the digest file the environment names.
//! Not ported: the automatic short-form fill (Task 10d2) and the notices (10d3).

mod choose;
mod digest;
mod layout;
mod start;
#[cfg(test)]
mod tests;

pub use choose::{Choice, choose};
pub use digest::{Digest, Unsupported, read_digest, topics_of};
pub use start::{Start, Stats, start};
