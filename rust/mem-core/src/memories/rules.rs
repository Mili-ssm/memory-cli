//! The lessons that load as rules at session start: which ones, in what order, and the text
//! (`memory_cli/memories/rules.py`, `digest/lessons.py` reading, `commands/curate._got_worse`).
//!
//! Pure over lists of memories and a date, except [`start`], which reads the digest file the environment names, and
//! [`write_digest`].
//! Not ported: the notices (10d3).

mod choose;
mod digest;
mod layout;
mod print;
mod start;
#[cfg(test)]
mod tests;

pub use choose::{Choice, choose};
pub(crate) use choose::{OVER, eligible};
pub use digest::{
    Counts, Digest, DigestFormatError, DigestPair, DigestState, Heading, Proposal, Proposals,
    Ruled, Topics, Unhashable, Verdict, Verdicts, Work, asked_print, blocks, decide, heading_key,
    heading_print, heading_problem, line_key, line_print, line_problem, pair_text, pairs, pruned,
    read_digest, topics_of, validate, verdicts_of, work, write_digest,
};
pub use print::{Parts, failed_after_load, more_lines, parts};
pub use start::{Start, Stats, start};
