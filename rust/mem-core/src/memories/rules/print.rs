//! What `mem rules` prints beyond the session start text (`commands/memory/listing.py`: `_rules_print`, `_rules_more`,
//! `_rules_more_line`; `memories/rules.py::topic_counts`).

use super::super::sightings::mark_words;
use super::super::{Memory, Unsupported};
use super::choose::{Choice, OVER, mark_of, shown_text};
use super::digest::{read_digest, topics_of};
use super::layout::{Speaking, block, index_lines};
use super::start::layout;
use crate::config::{Env, data_dir};
use crate::py::squash;
use std::collections::HashMap;

const UNMARKED: &str =
    "A lesson without a mark was confirmed by the user; a mark tells how widely another one held.";
/// `_CLAIM_PREVIEW_CHARS`: a claim longer than this is cut in a listing.
const CLAIM_PREVIEW_CHARS: usize = 160;

/// The two parts of the rules text `mem rules` prints: the block and the index lines after it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub block: Vec<String>,
    pub index: Vec<String>,
}

/// The block and the index lines of `choice` in the layout `--layout` names, else the environment's.
///
/// # Errors
/// [`Unsupported`] for a digest file Python's `json` reads and Rust does not, and for a handle the digest path cannot
/// encode (Python raises there).
pub fn parts(
    choice: &Choice,
    global: &[Memory],
    layout_arg: Option<&str>,
    today: &str,
    env: &Env,
) -> Result<Parts, Unsupported> {
    let digest = read_digest(data_dir(env).as_deref())?;
    let topics = topics_of(global, today);
    let speaking = (!digest.is_empty()).then_some(Speaking {
        digest: &digest,
        topics: &topics,
    });
    let unhashable = |_| Unsupported::new("a handle the digest cannot encode");
    Ok(Parts {
        block: block(choice, layout_arg.unwrap_or_else(|| layout(env)), speaking)
            .map_err(unhashable)?,
        index: index_lines(choice, speaking).map_err(unhashable)?,
    })
}

/// The lessons that failed after they loaded: `m:<handle>\t<words>`.
#[must_use]
pub fn failed_after_load(choice: &Choice) -> Vec<String> {
    let over = choice.left.iter().filter(|(_, why)| *why == OVER);
    choice
        .loaded
        .iter()
        .copied()
        .chain(over.map(|(m, _)| *m))
        .filter_map(|m| {
            let words = mark_words(m);
            (!words.is_empty()).then(|| format!("m:{}\t{words}", m.handle))
        })
        .collect()
}

/// `preview`: the claim on one line, cut with an ellipsis.
fn preview(claim: &str) -> String {
    let flat = squash(claim);
    if flat.chars().count() <= CLAIM_PREVIEW_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(CLAIM_PREVIEW_CHARS - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// `topic_counts`: the topics of the lessons left out, most first.
fn topic_order<'a>(choice: &Choice<'a>) -> Vec<&'a str> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (m, _) in &choice.left {
        if let Some(topic) = m.topic.as_deref().filter(|t| !t.is_empty()) {
            *counts.entry(topic).or_default() += 1;
        }
    }
    let mut sorted: Vec<_> = counts.into_iter().collect();
    sorted.sort_by(|(ta, na), (tb, nb)| {
        nb.cmp(na)
            .then_with(|| crate::files::code_points(ta).cmp(crate::files::code_points(tb)))
    });
    sorted.into_iter().map(|(topic, _)| topic).collect()
}

fn own_topic(m: &Memory) -> Option<&str> {
    m.topic.as_deref().filter(|t| !t.is_empty())
}

fn row(m: &Memory, why: &str) -> String {
    format!(
        "m:{}\t{}\t{why}\t{}\t{}\t{}\t{}",
        m.handle,
        m.scope.name(),
        mark_of(m),
        own_topic(m).unwrap_or("-"),
        preview(&shown_text(&m.claim, m)),
        Some(mark_words(m))
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| "-".to_owned()),
    )
}

/// `mem rules --more [topic]`: the lines of the lessons left out (all, or one topic), then the closing line.
#[must_use]
pub fn more_lines(choice: &Choice, topic: Option<&str>) -> Vec<String> {
    let shown: Vec<_> = choice
        .left
        .iter()
        .filter(|(m, _)| topic.is_none_or(|t| own_topic(m).unwrap_or("other") == t))
        .collect();
    let mut lines = Vec::new();
    if shown.is_empty() {
        lines.push(format!(
            "No lessons left out{}",
            // an empty topic matches nothing and is not named, as Python's `if topic` has it
            topic
                .filter(|t| !t.is_empty())
                .map_or_else(|| ".".to_owned(), |t| format!(" under {t}."))
        ));
        return lines;
    }
    lines.push(UNMARKED.to_owned());
    let groups = topic_order(choice).into_iter().map(Some).chain([None]);
    for group in groups {
        lines.extend(
            shown
                .iter()
                .filter(|(m, _)| own_topic(m) == group)
                .map(|(m, why)| row(m, why)),
        );
    }
    lines.push("mem show m:<handle> prints a whole lesson.".to_owned());
    lines
}
