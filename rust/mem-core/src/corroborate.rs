//! The pure decisions of the background corroboration pass (`memory_cli/corroborate/decide.py`): which projects and
//! memories count, their fingerprints and prompt lines, what of a model's answer holds, and the actions of a group.
//!
//! No clock, registry, git or file system is read here: today's date, the registry, the lifetimes, the tracked
//! handles and each project's key come in as parameters.

mod actions;
mod apply;
mod collect;
mod fill;
mod fingerprint;
mod groups;
mod pass;
mod reword;
mod sessions;
mod verdicts;

pub use actions::{Action, ActionKind, actions};
pub use apply::{
    CaseArgs, REMEMBER_BODY, case_confirms, first_case, has_verdict, planned, refused_by_verdict,
    remember_args, stable_key,
};
pub use collect::{Lesson, MAX_LESSONS, Project, ProjectMemories, collect, counted_projects};
pub use fill::{
    CheckItem, DryItem, FILL_CAP, FILL_FAILURES, FillItem, FillRecord, FillState, Filled, Known,
    check_lines, claim_unchanged, dry_items, dry_text, fill_candidates, fill_fingerprint,
    fill_lines, fill_problem, fill_records, fill_wont_write, item_refusal, load_flag, parse_item,
    scope_name, screen_proposals, user_wrote_short, validate_check, validate_fill,
};
pub use fingerprint::{fingerprint, lesson_fingerprint, lesson_lines};
pub use groups::{Group, MAX_GROUPS, validate_groups, verification_lines};
pub use pass::{
    Ending, Judged, Line, MAX_RETRIES, Pairs, count_judgement, marks_after, next_state,
    plan_report, refused_marks, skip_reason, without_refused,
};
pub use reword::{
    Proposal, REWORD_ATTEMPTS, REWORD_CAP, Survivor, reword_blocks, reword_candidates, reword_key,
    reword_open, reword_outcome, reword_state_after, reword_survivors, same_text, validate_reword,
};
pub use reword::{
    RewordState, SheetRow, check_reasons, reword_fingerprint, reword_give_ups, reword_sheet,
    reword_still_open,
};
pub use sessions::{CODEX_IO_ADDENDUM, SessionLimits, Spend, session_spec};
pub use verdicts::validate_verdicts;

/// A lesson a session is asked about: its id in the pass and its record.
pub type Item<'a> = (String, &'a crate::memories::Memory);

/// What a model reads: the lines of each block, a blank line between blocks.
fn blocks(all: impl Iterator<Item = Vec<String>>) -> String {
    let mut text = all
        .map(|lines| lines.join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

/// The first lines of a lesson's block: `id`, `claim` and, when it has one, `context`, each on one line.
fn heading(id: &str, claim: &str, context: Option<&str>) -> Vec<String> {
    let mut lines = vec![
        format!("id: {id}"),
        format!("claim: {}", crate::py::squash(claim)),
    ];
    let context = crate::py::squash(context.unwrap_or(""));
    if !context.is_empty() {
        lines.push(format!("context: {context}"));
    }
    lines
}
