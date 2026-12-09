//! A `.settle-log` line as `_append_log` writes it: `json.dumps(entry, ensure_ascii=False)` and a newline, the keys
//! in the order Python's dict holds them.

use crate::files::code_points;
use crate::memories::Memory;
use crate::py::{is_space, squash};
use crate::session::settle::state::write_string;

/// `CLAIM_WIDTH`.
const CLAIM_WIDTH: usize = 70;

/// One settling: the keys of the entry, in order.
pub(super) struct Settling<'a> {
    pub(super) seq: i64,
    pub(super) date: &'a str,
    pub(super) decision: &'a str,
    pub(super) older: &'a Memory,
    pub(super) newer: &'a Memory,
    pub(super) reason: &'a str,
    /// The handle, then the sha of its file before and after, of each record the action changed.
    pub(super) files: Vec<(String, String, String)>,
    pub(super) partial: bool,
}

/// `_short`: the text, cut to `CLAIM_WIDTH` characters with an ellipsis.
fn short(text: &str) -> String {
    if text.chars().count() <= CLAIM_WIDTH {
        return text.to_owned();
    }
    let cut: String = text.chars().take(CLAIM_WIDTH - 1).collect();
    format!("{}…", cut.trim_end_matches(is_space))
}

fn string(text: &str) -> String {
    let mut out = String::new();
    write_string(&mut out, text, false);
    out
}

/// `_claims`: the claims of both sides, spaces squashed and cut.
fn claims(older: &Memory, newer: &Memory) -> String {
    format!(
        "{{\"older\": {}, \"newer\": {}}}",
        string(&short(&squash(&older.claim))),
        string(&short(&squash(&newer.claim)))
    )
}

/// The line of a settling, with its newline.
pub(super) fn line(entry: &Settling) -> String {
    let files: Vec<String> = entry
        .files
        .iter()
        .map(|(handle, before, after)| {
            format!(
                "{}: {{\"before\": {}, \"after\": {}}}",
                string(handle),
                string(before),
                string(after)
            )
        })
        .collect();
    let partial = if entry.partial {
        ", \"partial\": true"
    } else {
        ""
    };
    format!(
        "{{\"seq\": {}, \"date\": {}, \"decision\": {}, \"older\": {}, \"newer\": {}, \"reason\": {}, \"files\": {{{}}}, \"claims\": {}{partial}}}\n",
        entry.seq,
        string(entry.date),
        string(entry.decision),
        string(&entry.older.handle),
        string(&entry.newer.handle),
        string(entry.reason),
        files.join(", "),
        claims(entry.older, entry.newer),
    )
}

/// The handles in code point order, for a key that sorts them.
pub(super) fn code_point_order(a: &str, b: &str) -> std::cmp::Ordering {
    code_points(a).cmp(code_points(b))
}
