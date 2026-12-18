//! The decisions of `mem-research` as a library (`memory_cli/research/checks.py` and the page fetch of
//! `research/web.py`): what may leave the machine, what a web page or a model claims, and which `mem` calls follow.
//! No session, run folder or command line here, and nothing runs a process but [`pdf`].
//!
//! This is a security gate, so every function **fails closed**: where Rust cannot judge exactly as Python 3.12
//! does (a character Unicode 15.0 and this build disagree on, a non-ASCII digit, a codec this port does not
//! decode, JSON that Python reads and the model cannot hold), the answer is a refusal with its own reason, never
//! a pass. Those refusals are the only places where Rust is stricter than Python; each is named where it happens.
//!
//! - [`gate`]: `web_input` and `question_problem`, the secret and forbidden-term checks of what goes to the web.
//! - [`items`]: the ids of the web prompt and `parse_web_reply`.
//! - [`text`]: `normalize` and `select_passages`.
//! - [`rows`]: `check_rows`, the page check of the web session's rows (the fetch is a function it is given).
//! - [`finding`]: `finding_problem`, a finding against its quote.
//! - [`plan`]: `plan_commands` and [`Plan::run`], the report of `apply`; the caller runs each `mem` call.
//! - [`page`] and [`pdf`]: `fetch_text` over `net::fetch` and `pdftotext`.
//!
//! Not ported (ruling P4): `quote_found`, which only tests call.

mod chars;
pub mod finding;
pub mod gate;
pub mod items;
pub mod page;
pub mod pdf;
pub mod plan;
pub mod rows;
pub mod text;
mod url;

pub use chars::unfit;
pub use finding::finding_problem;
pub use gate::{
    Chosen, Cleared, Dropped, ListState, Note, Notice, Origin, Question, Scope, Terms, WebInput,
    load_terms, question_problem, web_input,
};
pub use items::{Item, QUESTION, WebReply, item_ids, parse_web_reply};
pub use page::{Call, PageError, PageFetcher, fetch_text};
pub use plan::{Command, CommandResult, Failed, Plan, Refused, Report, mem_argv, plan_commands};
pub use rows::{Checked, DroppedRow, Entry, SourceKind, Stance, check_rows};
pub use text::{normalize, select_passages};
