//! The pure decisions of `mem-synthesize` (`memory_cli/synthesize/`), as functions of text and values: what the
//! checker's report says, which parts of a synthesis a session gets, what is written into a session's input and
//! into a `mem synthesis refs` proposal list, how an answer is read, the done list and the tables a run prints. The
//! sessions, the files and the command line stay with the caller: every function here reads no file and no clock.
//!
//! A model's answer is untrusted text: an odd one gives what Python gives (an empty list, a line counted as
//! unreadable), never a panic. The text written to a file, a prompt or a `mem` command equals Python's. Where a
//! number in a model's text is longer than `i128` it saturates (Python's `int` is unbounded, and refuses past 4300
//! digits with an exception).
//!
//! Map from Python: `pipeline.py` is [`units_view`], [`report`], [`sections`], [`summary`]; `references.py` is [`select`],
//! [`answer`], [`done`]; `run.py` and `topics.py` are [`topics`] and [`table`]; `backfill.py` is [`backfill`].

pub mod answer;
pub mod backfill;
pub mod done;
pub mod pipe;
pub mod report;
pub mod sections;
pub mod select;
pub mod summary;
pub mod table;
pub mod topics;
pub mod units_view;
