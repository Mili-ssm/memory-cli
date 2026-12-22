//! The unattended synthesis split (`entry/split_auto.py`): one candidate per run, proposed by an editor session and
//! approved by a checker session. It reconciles a split intent left by an interrupted run (Python's or ours, the files
//! are the same), picks at most one unambiguous candidate from `mem curate --notes`, asks a tool-free editor session
//! for the two texts, previews them with `mem synthesis split --preview`, asks a tool-free checker session to approve
//! them by digest, and only then applies them with `mem synthesis split --apply FILE --group G`, a group reserved in
//! an intent file written before the apply. That command revalidates everything; any doubt leaves the store unchanged
//! and the failure visible. Undo route: `mem synthesis split --undo G`.
//!
//! No binary starts it: `mem-auto` calls [`run_locked`], under the run lock it holds.

mod apply;
mod ask;
mod check;
mod pick;
mod propose;
mod reconcile;
mod run;
mod run_locked;
#[cfg(test)]
mod tests;

pub use run_locked::run_locked;

/// What one attempt did (`SplitResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct SplitResult {
    /// What the sessions cost, in USD.
    pub cost: f64,
    /// Whether every session reported its cost.
    pub cost_known: bool,
    pub failures: Vec<String>,
    /// The committed group and the command that takes it back.
    pub group: Option<String>,
    pub undo: Option<String>,
    /// The checker abstained or the preview refused: a decision, recorded for this snapshot.
    pub declined: bool,
}

impl Default for SplitResult {
    fn default() -> Self {
        Self {
            cost: 0.0,
            cost_known: true,
            failures: Vec::new(),
            group: None,
            undo: None,
            declined: false,
        }
    }
}
