//! Memories: the record, its vocabularies and how the engine reads them (`memory_cli/memories/{model,parse}.py`).
//!
//! Reading is lenient: a bad optional value reads as absent, and a file that cannot be read or lacks a required
//! field becomes a record with `error` set, never a failure of the load. Writing is `write` (`update`, `log_before`).

pub mod background;
mod command;
mod confirm;
mod curate;
mod curation;
mod distinct;
mod edges;
mod edit;
mod folders;
mod lifetimes;
mod lifetimes_report;
mod listing;
mod load;
pub mod locations;
mod mark;
mod matching;
mod merge;
mod merge3;
mod model;
mod move_memory;
mod outcome;
mod pair;
mod parse;
mod project_children;
mod project_link;
mod project_registry;
mod promote;
mod remember;
mod restore;
pub mod rules;
pub mod scan;
mod scrub;
pub mod search;
mod show;
mod sightings;
mod supersede;
mod terms;
mod triage;
mod unsupported;
mod write;

pub use command::act::Call as HandleCall;
pub use command::date_parses;
pub use command::end::span_parses;
pub use command::screen::{Screened, make_terms_list, screen_refusing};
pub use command::{READ_ONLY_MEMORIES, in_read_only_store, run_locked, writable_store};
pub use confirm::{Call, Options as ConfirmOptions, run as confirm};
pub use curate::{
    Action as CurateAction, Attach as CurateAttach, Call as CurateCall, MemoryFiles,
    Only as CurateOnly, SynthesisBlock, SynthesisReader, apply_safe, curate, curate_done,
    memory_files, parse_actions,
};
pub use curation::{
    Attempts, Decisions, Due, FILL_ATTEMPTS, Fill, Folder, LABELS, Marks, Options, PAIR_WORK,
    Passes, Scan, Since, attempt_count, claim_digest, decisions, due_counts, due_line, fill_key,
};
pub use distinct::{distinct, distinct_deferral, distinct_pair};
pub use edit::{Edited, Load as EditLoad, Options as EditOptions, asks_nothing, edit};
pub(crate) use lifetimes::lapsed_days;
pub use lifetimes_report::{LifetimesCall, lifetimes_report};
pub use listing::{
    MemoriesCall, MemoriesOptions, More, RulesCall, Shape, StatsCall, UnreadCall, Which, memories,
    memory_line, rules as rules_listing, rules_unread,
};
pub(crate) use load::live_file_count;
pub use load::{load_memories, load_memories_within, to_json};
pub use mark::{forget, refute};
pub(crate) use matching::flagged_words;
pub use matching::{
    Budget, MIN_TERMS, POSSIBLE, Pair, PairSearch, Related, STRONG, Tokens, containment,
    differing_words, is_stopword, pairs, pairs_by, refuted_pairs, related_records, terms,
    token_set, tokenize, without_stopwords,
};
pub use merge::{Change, Merging, merge, merge_pair, pair_decision, with_lifetime_problems};
pub use merge3::{Merge, merge_texts};
pub use outcome::{
    Deferral, Kind, Outcome, defer, defer_byte_exact, defer_shape, defer_unported, done,
};
pub use pair::PairFailure;

use model::SHORT_LIMIT;
pub use model::{
    GLOBAL_DIR, KINDS, MANUAL, Memory, ORIGINS, PROJECT_DIR, REACHES, STATUSES, Scope, TRIAGES,
    WEIGHTS, valid_short, valid_topic, valid_triage_reason,
};
pub(crate) use model::{short_fault, short_problems};
pub use move_memory::move_memory;
pub use parse::parse_text;
pub use project_children::{ProjectsChildrenCall, projects_children};
pub(crate) use project_link::names_a_link;
pub use project_link::{
    ProjectUnlinkRequest, Request as ProjectLinkRequest, link_project, unlink_project,
};
pub use project_registry::{ProjectsListCall, projects_add, projects_list, projects_remove};
pub use promote::{Options as PromoteOptions, promote};
pub use remember::{
    Call as RememberCall, Remembered, may_hold_secret, run as remember, same_claim, slug_of,
    uncertain, words as claim_words,
};
pub use restore::{
    GroupMember, Logged, group_members, last_logged, log_undone, put_back, put_back_in,
    replace_text, restore,
};
pub(crate) use restore::{Undone, entry_keys};
pub use show::{
    Call as ShowCall, Shown as MemoryShown, found as memories_found, show as show_memories,
};
pub use sightings::standing;
pub(crate) use sightings::{
    case_of, counted, got_worse, has_case, projects, quarantined, session_key, sessions,
    sighting_entry, tallies, version_list,
};
pub use supersede::{supersede, supersede_deferral, supersede_pair};
pub use terms::{Class as TermsClass, Request as TermsRequest, terms_command};
pub use triage::{Verb as TriageVerb, triage};
pub use unsupported::Unsupported;
pub use write::{
    Changes, UpdateError, group_line, log_before, log_text_before, moved_group_line, text_line,
    update, writable,
};
