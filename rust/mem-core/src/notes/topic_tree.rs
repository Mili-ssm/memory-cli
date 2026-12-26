//! `mem topics`: the topic tree with note counts (`commands.read.topic_tree`). The command layer (printing) lives in
//! the binary.

use super::Stop;
use super::discover;
use super::find::{Filters, matching_notes};
use super::meta::get;
use super::topics::{Topics, unknown_topic_message};
use crate::files;
use crate::yaml::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// One line of the tree: how deep it sits, the topic id and the notes `find --topic <id>` returns for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub depth: usize,
    pub id: String,
    pub notes: usize,
}

/// The rows in tree order and the warnings Python prints on stderr for the notes it skips.
#[derive(Debug, Default)]
pub struct Tree {
    pub rows: Vec<Row>,
    pub warnings: Vec<String>,
}

/// The tree below `topic`, or below every domain when there is none (an empty id is none).
///
/// # Errors
/// [`Stop`]: an unknown topic or a topics file Python rejects (its message), or a case left to Python (among them a
/// path whose `stat` fails for another reason than being missing).
pub fn topic_tree(root: &Path, topic: Option<&str>) -> Result<Tree, Stop> {
    // Python 3.12 raises on a stat that fails for another reason than a missing path; its text is not reproduced.
    if files::stat_raises(&root.join("topics.yaml")) || discover::stat_raises(root) {
        return Err(Stop::Unsupported);
    }
    let known = Topics::load_worded(root)?;
    let topic = topic.filter(|t| !t.is_empty());
    if let Some(topic) = topic
        && !known.contains(topic)
    {
        return Err(unknown_topic_message(topic, &known).map_or(Stop::Unsupported, Stop::Message));
    }
    let matched = matching_notes(root, &Filters::default())?;
    let counts = counts(&known, &matched.notes);
    let mut rows = Vec::new();
    for top in tops(&known, topic) {
        walk(&known, &counts, top, 0, &mut rows);
    }
    Ok(Tree {
        rows,
        warnings: matched.warnings,
    })
}

/// Where the walk starts: the asked topic, else every domain in code point order.
fn tops<'a>(known: &'a Topics, topic: Option<&'a str>) -> Vec<&'a str> {
    if let Some(topic) = topic {
        return vec![topic];
    }
    let mut domains: Vec<&str> = known.domains().collect();
    domains.sort_by(|a, b| files::code_points(a).cmp(files::code_points(b)));
    domains
}

/// Per topic, the notes that list it or a topic below it (each note once).
fn counts<'a>(known: &'a Topics, notes: &[super::Note]) -> HashMap<&'a str, usize> {
    let mut counts = HashMap::new();
    for note in notes {
        let Some(Value::List(listed)) = get(&note.meta, "topics") else {
            continue;
        };
        let mut reached: HashSet<&str> = HashSet::new();
        for id in listed.iter().filter_map(|t| match t {
            Value::Str(id) => known.ids().find(|known| known == id),
            _ => None,
        }) {
            reached.insert(id);
            reached.extend(known.ancestors(id));
        }
        for id in reached {
            *counts.entry(id).or_insert(0) += 1;
        }
    }
    counts
}

fn walk(
    known: &Topics,
    counts: &HashMap<&str, usize>,
    id: &str,
    depth: usize,
    rows: &mut Vec<Row>,
) {
    rows.push(Row {
        depth,
        id: id.to_owned(),
        notes: counts.get(id).copied().unwrap_or(0),
    });
    let mut children: Vec<&str> = known
        .ids()
        .filter(|child| known.parent(child) == Some(id) && !rows.iter().any(|r| r.id == *child))
        .collect();
    children.sort_by(|a, b| files::code_points(a).cmp(files::code_points(b)));
    for child in children {
        walk(known, counts, child, depth + 1, rows);
    }
}

#[cfg(test)]
mod tests;
