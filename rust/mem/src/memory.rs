//! The commands that write memories: `mem confirm` / `mem observe`, `mem remember`, `mem move`, `mem merge` and `mem memory edit`, and the listings `mem memories` and `mem rules`. As the Python package
//! `memory_cli/commands/memory/` (`marks.py`, `moves.py`, `pairs.py`, `remember.py`).

pub(crate) mod confirm;
pub(crate) mod curate;
pub(crate) mod edit;
pub(crate) mod mark;
pub(crate) mod memories;
pub(crate) mod merge;
pub(crate) mod moves;
pub(crate) mod remember;
pub(crate) mod rules;
pub(crate) mod settle_pending;
pub(crate) mod triage;
