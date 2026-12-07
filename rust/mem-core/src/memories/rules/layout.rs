//! How the loaded lessons print: the block in its three layouts, and the line for those that did not fit
//! (`rules.block`, `grouped`, `_digested`, `index_lines`, `more_line`).

use super::super::{Memory, Scope};
use super::choose::{Choice, INDEX, OVER, RULES_LIMIT, entry, line};
use super::digest::{Digest, Unhashable};
use crate::files::code_points;
use std::collections::{BTreeMap, HashMap, HashSet};

const INDEX_LIMIT: usize = 1600;
/// Characters of topic headings printed; a heading is at most 80.
const HEADINGS_LIMIT: usize = 800;
const HEADER: &str = "memory: lessons learned in earlier sessions. Apply them with judgment: follow one unless you have a reason not to, and mention a skipped one only when it matters to the user. A lesson without a mark was confirmed by the user; a mark tells how widely another one held.";

pub(super) type Topics<'a> = HashMap<String, Vec<&'a Memory>>;

/// The digest and the topics it may speak for; present only when the file holds a topic.
#[derive(Clone, Copy)]
pub(super) struct Speaking<'a, 'b> {
    pub(super) digest: &'a Digest,
    pub(super) topics: &'a Topics<'b>,
}

fn by_topic<'a>(choice: &Choice<'a>) -> Vec<(&'a str, Vec<&'a Memory>)> {
    let mut groups: Vec<(&str, Vec<&Memory>)> = Vec::new();
    for m in &choice.loaded {
        let topic = m
            .topic
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or("other");
        match groups.iter_mut().find(|(t, _)| *t == topic) {
            Some((_, found)) => found.push(m),
            None => groups.push((topic, vec![m])),
        }
    }
    if let Some(at) = groups.iter().position(|(t, _)| *t == "other") {
        let other = groups.remove(at);
        groups.push(other);
    }
    groups
}

/// The loaded lessons under a `<topic>:` line each, topics in the order of their first lesson; no topic: `other:`.
fn grouped(choice: &Choice) -> Vec<String> {
    by_topic(choice)
        .into_iter()
        .flat_map(|(topic, ms)| {
            std::iter::once(format!("{topic}:")).chain(ms.into_iter().map(line))
        })
        .collect()
}

type Item<'a> = (&'a Memory, Option<&'a str>);
type Plan<'a> = Vec<(&'a str, Option<&'a str>, Vec<Item<'a>>)>;

/// Per topic: its name, its heading when one fits, and (lesson, its fresh line) in the order they print.
fn digest_plan<'a>(
    choice: &Choice<'a>,
    speaking: Speaking<'a, 'a>,
) -> Result<Plan<'a>, Unhashable> {
    let (mut used_heads, mut heads_open) = (0, true);
    let mut plan = Vec::new();
    for (topic, ms) in by_topic(choice) {
        let lessons = speaking.topics.get(topic).filter(|l| !l.is_empty());
        let head = match lessons {
            Some(lessons) => speaking.digest.heading(topic, lessons)?,
            None => None,
        };
        let fits = head.is_some_and(|h| used_heads + h.chars().count() <= HEADINGS_LIMIT);
        if let (Some(lessons), Some(head), true, true) = (lessons, head, heads_open, fits) {
            used_heads += head.chars().count();
            let mut items: Vec<Item> = Vec::new();
            for m in ms {
                let text = if m.scope == Scope::Global {
                    speaking.digest.line(topic, m, lessons)?
                } else {
                    None
                };
                items.push((m, text));
            }
            let (with, without): (Vec<Item>, Vec<Item>) =
                items.into_iter().partition(|(_, text)| text.is_some());
            plan.push((topic, Some(head), [with, without].concat()));
        } else {
            heads_open = heads_open && head.is_none(); // a fresh heading that did not fit closes the rest
            plan.push((topic, None, ms.into_iter().map(|m| (m, None)).collect()));
        }
    }
    Ok(plan)
}

/// The lines of a plan; a digest line prints only while every short form still to come fits under the limit.
fn printed(plan: &Plan) -> Vec<String> {
    let mut pending: Vec<usize> = plan
        .iter()
        .flat_map(|(_, _, items)| items.iter().map(|(m, _)| line(m).chars().count() + 1))
        .collect();
    pending.reverse(); // popped from the front of the printed order
    let (mut out, mut used, mut lines_open) = (Vec::new(), 0, true);
    for (topic, head, items) in plan {
        out.push(match head {
            Some(head) => format!("{topic}: {head}"),
            None => format!("{topic}:"),
        });
        for (m, text) in items {
            let mut short = pending.pop().unwrap_or(0);
            let mut shown = line(m);
            if let (Some(text), true) = (text, lines_open) {
                let digested = entry(text, m);
                let size = digested.chars().count() + 1;
                if used + size + pending.iter().sum::<usize>() <= RULES_LIMIT {
                    shown = digested;
                    short = size;
                } else {
                    lines_open = false;
                }
            }
            used += short;
            out.push(shown);
        }
    }
    out
}

/// `rules.block`: the header and the loaded lessons; nothing when none loads.
///
/// # Errors
/// [`Unhashable`] when the digest path would fail in Python (a handle it cannot encode).
pub(super) fn block(
    choice: &Choice,
    layout: &str,
    speaking: Option<Speaking>,
) -> Result<Vec<String>, Unhashable> {
    if choice.loaded.is_empty() {
        return Ok(Vec::new());
    }
    let body = match (layout, speaking) {
        ("digest", Some(speaking)) => printed(&digest_plan(choice, speaking)?),
        ("digest" | "grouped", _) => grouped(choice),
        _ => choice.loaded.iter().map(|m| line(m)).collect(),
    };
    Ok(std::iter::once(HEADER.to_owned()).chain(body).collect())
}

fn not_fitted<'a>(choice: &Choice<'a>) -> Vec<&'a Memory> {
    choice
        .left
        .iter()
        .filter(|(_, why)| *why == OVER || *why == INDEX)
        .map(|(m, _)| *m)
        .collect()
}

/// How many lessons did not fit.
pub(super) fn not_fitted_count(choice: &Choice) -> usize {
    not_fitted(choice).len()
}

/// `More lessons (mem rules --more <topic>): topic N, ...`; the topics that do not fit the index limit are summed
/// as `and N more in M topics`. `entries` are the printed forms of `names`.
fn more_text(names: &[(String, usize)], entries: &[String]) -> String {
    let top = "More lessons (mem rules --more <topic>):";
    for kept in (1..=entries.len()).rev() {
        let rest = &names[kept..];
        let tail = if rest.is_empty() {
            String::new()
        } else {
            format!(
                ", and {} more in {} topic{}",
                rest.iter().map(|(_, n)| n).sum::<usize>(),
                rest.len(),
                if rest.len() == 1 { "" } else { "s" }
            )
        };
        let text = format!("{top} {}{tail}", entries[..kept].join(", "));
        if text.chars().count() <= INDEX_LIMIT {
            return text;
        }
    }
    format!("{top} {}", entries[0]) // one topic always prints, even past the limit
}

/// The counts of the lessons left out by topic, most first; the ones without a topic count as `other`.
fn left_counts(left: &[&Memory]) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for m in left {
        if let Some(topic) = m.topic.as_deref().filter(|t| !t.is_empty()) {
            *counts.entry(topic.to_owned()).or_default() += 1;
        }
    }
    let other = left
        .iter()
        .filter(|m| m.topic.as_deref().is_none_or(str::is_empty))
        .count();
    if other > 0 {
        counts.insert("other".into(), other);
    }
    let mut sorted: Vec<_> = counts.into_iter().collect();
    sorted.sort_by(|(ta, na), (tb, nb)| {
        nb.cmp(na)
            .then_with(|| code_points(ta).cmp(code_points(tb)))
    });
    sorted
}

/// The one line for the lessons that did not fit, without headings; the path of a store with no fresh digest.
#[must_use]
pub(super) fn more_line(choice: &Choice) -> Option<String> {
    let left = not_fitted(choice);
    if left.is_empty() {
        return None;
    }
    let names = left_counts(&left);
    let entries: Vec<String> = names.iter().map(|(t, n)| format!("{t} {n}")).collect();
    Some(more_text(&names, &entries))
}

/// The line after the block for the lessons that did not fit, with a fresh heading after each topic not shown
/// above; `more_line` when no heading is fresh.
///
/// # Errors
/// [`Unhashable`] when the digest path would fail in Python (a handle it cannot encode).
pub(super) fn index_lines(
    choice: &Choice,
    speaking: Option<Speaking>,
) -> Result<Vec<String>, Unhashable> {
    let left = not_fitted(choice);
    if let (false, Some(speaking)) = (left.is_empty(), speaking.filter(|s| !s.topics.is_empty())) {
        let names = left_counts(&left);
        let mut heads: HashMap<&str, Option<&str>> = HashMap::new();
        for (topic, _) in &names {
            if let Some(lessons) = speaking.topics.get(topic) {
                heads.insert(topic, speaking.digest.heading(topic, lessons)?);
            }
        }
        if heads.values().any(Option::is_some) {
            let shown: HashSet<&str> = choice
                .loaded
                .iter()
                .map(|m| {
                    m.topic
                        .as_deref()
                        .filter(|t| !t.is_empty())
                        .unwrap_or("other")
                })
                .collect();
            let entries: Vec<String> = names
                .iter()
                .map(|(t, n)| match heads.get(t.as_str()).copied().flatten() {
                    Some(head) if !shown.contains(t.as_str()) => format!("{t} {n} ({head})"),
                    _ => format!("{t} {n}"),
                })
                .collect();
            return Ok(vec![more_text(&names, &entries)]);
        }
    }
    Ok(more_line(choice).into_iter().collect())
}
