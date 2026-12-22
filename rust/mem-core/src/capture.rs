//! The core of `mem-capture` (`memory_cli/capture/`): what a transcript becomes before a model reads it and what
//! comes back from the model, and the files the capture reads and keeps. The sessions, the `mem` children and the
//! command line stay with the caller.
//!
//! - Reading: [`lines`] splits a transcript as Python's text mode does, [`extract`] keeps a bounded window of
//!   events, decoded by [`claude`] (Claude Code transcripts) or [`codex`] (Codex rollouts) through the pieces of
//!   [`event_lines`].
//! - Checking: [`parts`] splits an extract, [`counts`](parts::counts) tallies its lines, [`validate`] keeps or
//!   drops the candidates a model proposes, with Python's reasons.
//! - Telling the model: [`prompt`] holds the brief, the recorded claims, the owner's rules and the session spec.
//! - Applying: [`apply`] decides what is skipped, builds the `mem` command lines and reads a `mem` answer into an
//!   outcome.
//! - Reading files: [`extract_path`] opens the transcript, [`prompt::rules_text`] the owner's instruction files,
//!   [`context`] the memories of a window; [`state`] reads and writes the background capture's state.
//! - The background capture: [`background`] holds what `auto` and `sweep` decide.
//!
//! A transcript is untrusted and the extract goes to a model: what Python leaves out (meta lines, compact
//! summaries, tool output beyond the first line of a failure, text that is not the owner's) is left out here too.
//! A lone surrogate in a JSON text (Python's `str` holds it, a Rust `String` cannot) reads as U+FFFD, one
//! code point as in Python, so lengths and offsets agree.

pub mod apply;
pub mod background;
pub mod claude;
pub mod codex;
pub mod context;
mod digits;
pub mod event_lines;
pub mod extract;
pub mod lines;
pub mod parts;
pub mod prompt;
pub mod state;
pub mod validate;
mod value;

pub use extract::{EXTRACT_LIMIT, Extract, extract, extract_limited, extract_path};
pub use parts::{PART_SIZE, counts, outcome, parts};
pub use validate::{Dropped, Kept, validate};

/// A line Python could not process (an exception that is not a JSON syntax error): the scan counts it as skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineError;

/// Tool names by call id, and which tools failed last: what a later result needs from an earlier line.
#[derive(Debug, Default, Clone)]
pub struct Tools {
    pub names: std::collections::HashMap<String, String>,
    pub failing: std::collections::HashMap<String, bool>,
    /// A Codex rollout of a subagent thread yields nothing (`session_meta` sets it).
    pub subagent: bool,
}
