//! The commands that read the store: `mem check`, `mem find`, `mem index`, `mem passages`, `mem review`, `mem search`, `mem search-eval`, `mem show`, `mem stats` and `mem topics`. As
//! `memory_cli/commands/read.py`, which holds their Python handlers.

mod args;
pub(crate) mod check;
pub(crate) mod find;
pub(crate) mod index;
pub(crate) mod passages;
pub(crate) mod related;
pub(crate) mod review;
pub(crate) mod search;
pub(crate) mod search_eval;
pub(crate) mod show;
pub(crate) mod stats;
pub(crate) mod topics;
