//! The git history of a store, ported from `memory_cli/core/store_history/`: `git_run` runs git as Python does (the
//! environment, the flags, the timeout, the error texts) behind the [`git_run::Runner`] seam, and `commit` stages
//! and commits the store under the commit lock.
//!
//! Not ported: `init` and `log`; a call that needs one is the caller's to hand to Python before it starts.

pub mod auto_state;
pub mod commit;
pub mod git_run;
pub mod merge_apply;
pub mod point;
pub mod sync;
pub mod trim;
