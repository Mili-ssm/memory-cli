//! What `mem-integrate` decides without a model (`memory_cli/integrate/` and the pure parts of
//! `entry/integrate.py`): its state files, the lines of a session's answer, the rows two sessions agree on, the
//! curation log read as a stack, and the undo of a run. Files are read and written only where Python's own module
//! does (`state`, `log`, `undo`); the sessions and the `mem` processes stay with the caller.
//!
//! Map from Python: `state.py` is [`state`], `answers.py` is [`answers`], `plan.py` is [`plan`], `log.py` is
//! [`log`], `undo.py` is [`undo`].
//!
//! A file Rust cannot read as Python does (a value its model does not hold, a log line only Python's `json` reads) is
//! never guessed at: the caller gets the reason and refuses.

pub mod answers;
pub mod log;
pub mod plan;
pub mod state;
pub mod undo;
