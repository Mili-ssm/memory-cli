//! Notes (literature, knowledge, research): discovery and lenient reading as `notes/note.py` does it
//! (`discover_notes`, `_read_note`, `split_frontmatter`). The frontmatter is loaded with the Hub profile and kept as
//! a value: field validation belongs to `mem check` and the writers, not to reading.

mod answer;
mod check;
mod curate;
mod discover;
mod distinct;
mod due;
mod edit_note;
mod fetch_sources;
mod find;
mod import;
mod index;
mod integrate;
mod mark;
mod meta;
mod new;
mod note_edit;
mod part;
mod passages;
mod problem;
mod project_synthesis;
mod recover;
mod related;
mod rename;
mod resolve;
mod restore;
mod search;
mod search_eval;
mod show;
mod split;
mod stats;
mod stop;
pub(crate) mod synthesis;
#[cfg(test)]
mod test_support;
mod topic_tree;
mod topics;
mod unify;

pub use check::{check, check_scoped};
pub use curate::curate_notes;
pub use discover::{discover_notes, to_json, unlisted_folder};
pub use distinct::{DistinctRequest, distinct_notes};
pub use due::{due_counts, review_lines};
pub use edit_note::{Request as EditRequest, edit_note};
pub use fetch_sources::{
    Network as FetchNetwork, Page as FetchedPage, Request as FetchSourcesRequest, fetch_page,
    fetch_sources,
};
pub use find::{
    Detail, Filters, HitOptions, Matched, format_hit, format_hit_with, matching_notes,
    short_handles,
};
pub use import::{Request as ImportRequest, import_notes, recover_import};
pub use index::{Rendered, apply_index, check_index, check_index_after, render_pending};
pub use integrate::candidates as integrate_candidates;
pub use integrate::rows::{Action, Row, parse_rows};
pub use integrate::{BadLog, IntegrateRowsRequest, Stamps, integrate_rows, integrate_stamps};
pub use mark::{Request as MarkRequest, Verb as MarkVerb, mark_note};
pub use new::{Request as NewRequest, new_note};
pub use part::{Lifted, NoteRequest, PartRequest, Verb, write_part};
pub use passages::{Found, Source, Unreadable, Window, literature_rels, passages, source_text};
pub use problem::Problem;
pub use project_synthesis::{
    NamedProject, PartShown as ProjectPartShown, Request as ProjectPartRequest,
    add_part as add_project_part, confirm_part as confirm_project_part,
    curation_block as project_curation_block, list_parts as list_project_parts, named_project,
    show_part as show_project_part,
};
pub use recover::{INTEGRATE_FOLDER, SPLIT_FOLDER, recover as recover_journal};
pub use related::{Related, related, title_of, unlinked_mentions};
pub use rename::{Request as RenameRequest, rename_note};
pub use resolve::{Resolved, ambiguous_text, resolve_note};
pub use restore::{Named, Request as RestoreRequest, named_record, restore_record};
pub use search::{CUTOFF, Corpus, Hit, link_targets, split_by_cutoff};
pub use search_eval::{EVAL_FILE, Eval, Report as EvalReport, Tally, search_eval};
pub use show::{Answer, Flags, Mode, note_block, synthesis_block};
pub use split::{
    SplitApplyRequest, candidate as split_candidate, split_apply, split_preview,
    status as split_status, undo as split_undo,
};
pub use stats::{Domain, KINDS, Summary, orphans_in, summarize};
pub use stop::Stop;
pub use synthesis::{
    AttachRequest, DetachRequest, Library, RefsRequest, Request as NewSynthesisRequest,
    SectionAction, SectionHit, SectionRequest, TopicsRequest, attach_note, change_refs,
    detach_note, judge_attach, list_syntheses, new_synthesis, replace_topics, restructure_section,
};
pub use topic_tree::{Row as TopicRow, Tree as TopicTree, topic_tree};
pub use topics::{Topics, TopicsError, TopicsFailure, unknown_topic_message};
pub use unify::{Request as UnifyRequest, unify_notes};

use crate::yaml::Value;

/// A note as the engine reads it: `meta` is whatever the frontmatter holds (`Null` for an empty block or an error).
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    /// `literature`, `knowledge` or `research`.
    pub kind: &'static str,
    /// The path below the notes root, `/`-separated.
    pub rel: String,
    pub meta: Value,
    pub body: String,
    pub body_line: usize,
    /// The text read, UTF-8 with LF endings and no BOM; empty when the file could not be read.
    pub text: String,
    pub error: Option<String>,
    pub error_line: usize,
}
