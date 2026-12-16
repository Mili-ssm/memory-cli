//! The commands that write notes, as the Python module `memory_cli/commands/edit.py`: `mem new` (`new`), `mem rename` (`rename`) and `mem unify` (`unify`) and `mem note confirm | dispute` (`note`).
//! `commands/sources.py` copies notes in: `mem import` and `mem import-recover` (`import`); it also fetches their sources: `mem fetch-sources` (`fetch_sources`).
//! `commands/synthesis.py` writes syntheses: `mem synthesis new` (`synthesis`) and `mem project-synthesis add` (`project_synthesis`); `commands/split.py` is `mem synthesis split` (`split`); `commands/integrate.py` is `mem synthesis integrate` (`integrate`).
//!
//! Not `memory/edit.rs`, which is `mem memory edit` (`commands/memory/edit.py`).

pub(crate) mod fetch_sources;
pub(crate) mod import;
pub(crate) mod integrate;
pub(crate) mod new;
pub(crate) mod note;
pub(crate) mod project_synthesis;
pub(crate) mod rename;
pub(crate) mod split;
pub(crate) mod synthesis;
pub(crate) mod unify;
