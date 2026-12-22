//! The pure decisions of the background corroboration pass (`memory_cli/corroborate/decide.py`): which projects and
//! memories count, their fingerprints and prompt lines, what of a model's answer holds, and the actions of a group.
//!
//! No clock, registry, git or file system is read here: today's date, the registry, the lifetimes, the tracked
//! handles and each project's key come in as parameters.

mod actions;
mod collect;
mod fingerprint;
mod groups;
mod verdicts;

pub use actions::{Action, ActionKind, actions};
pub use collect::{
    Lesson, MAX_LESSONS, Project, ProjectMemories, collect, counted_projects, repository_free,
};
pub use fingerprint::{fingerprint, lesson_fingerprint, lesson_lines};
pub use groups::{Group, MAX_GROUPS, validate_groups, verification_lines};
pub use verdicts::validate_verdicts;
