//! The git history of a store, ported from `memory_cli/core/store_history/`: `git_run` runs git as Python does (the
//! environment, the flags, the timeout, the error texts) behind the [`git_run::Runner`] seam, and `commit` stages
//! and commits the store under the commit lock; `point` is the commit point of a command (the decisions before any
//! effect, the commit, the sync and the words for stderr) and `trim` blanks the old `.curation-log` entries after it.
//!
//! Not ported: `log`; a call that needs it is the caller's to hand to Python before it starts.

pub mod auto_state;
pub mod commit;
pub mod git_run;
pub mod init;
pub mod merge_apply;
pub mod point;
pub mod sync;
pub mod trim;
