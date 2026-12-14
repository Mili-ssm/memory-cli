//! The "Curation due" count of the session start text (`commands/hooks.py`: `_DueScan`, `_index_count_due`,
//! `_index_due_counts`, `_index_due_line`, `PAIR_WORK`; `commands/curate.py`: `read_passes`, `read_marks`).
//!
//! Python leaves a folder out of the count, and marks the count incomplete, when counting it raises
//! (`_index_add_due`); Rust never prints a count Python would not, so each input that makes Python raise is
//! [`Unsupported`] here and the command defers to Python. Those inputs, found by reading `_decisions` and what it
//! calls: a file write time outside the years 1 to 9999 (`date.fromtimestamp` in `_changed_since`, with `since`); a
//! day whose date arithmetic overflows (`today - 90 days`, `today + lifetime`); a folder or project path that is not
//! UTF-8 (`project_key` encodes it). The state files cannot raise (`read_passes`, `read_marks` and `read_json` catch
//! every failure), and the loader and the pair search are total over what the loader returns.

use super::super::Memory;
use super::super::Unsupported;
use super::super::matching::Budget;
use super::fill::{Attempts, Fill, project_key};
use super::{LABELS, Options, Since, decisions};
use crate::config::{Env, data_dir};
use crate::files::resolve;
use crate::py::dates::iso_date;
use crate::py::json;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Claim comparisons the session start line may spend on pair searches, both folders together.
pub const PAIR_WORK: i64 = 150_000;

fn read_state(data: Option<&Path>, name: &str) -> Result<Option<Value>, Unsupported> {
    let Some(text) = data.and_then(|dir| json::read_text(&dir.join(name))) else {
        return Ok(None);
    };
    json::parse(&text).map_err(|json::OnlyPython| {
        Unsupported::new("a curation state file only Python's json reads")
    })
}

/// The date of the last curation pass per resolved memory folder (`read_passes`); anything unreadable reads as none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passes(HashMap<String, String>);

impl Passes {
    /// `read_passes` on `curated.json` in the data folder.
    ///
    /// # Errors
    /// [`Unsupported`] for text Python's `json` reads and Rust does not.
    pub fn read(env: &Env) -> Result<Self, Unsupported> {
        let Some(Value::Object(raw)) = read_state(data_dir(env).as_deref(), "curated.json")? else {
            return Ok(Self::default());
        };
        let dates: Option<HashMap<String, String>> = raw
            .into_iter()
            .map(|(folder, day)| Some((folder, iso_date(day.as_str()?).ok()?)))
            .collect();
        Ok(Self(dates.unwrap_or_default()))
    }

    /// The day of the last pass over `folder`, if any.
    pub(crate) fn get(&self, folder: &str) -> Option<&str> {
        self.0.get(folder).map(String::as_str)
    }

    /// The dates `curated.json` holds after a pass over `covered` (`_write_passes`): theirs replaced by `today`.
    #[must_use]
    pub fn after_pass(&self, covered: &[&str], today: &str) -> BTreeMap<String, String> {
        let mut known: BTreeMap<String, String> = self
            .0
            .iter()
            .map(|(folder, day)| (folder.clone(), day.clone()))
            .collect();
        for folder in covered {
            known.insert((*folder).to_owned(), today.to_owned());
        }
        known
    }
}

/// The decision keys the last pass recorded per resolved memory folder (`read_marks`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks(HashMap<String, HashSet<String>>);

impl Marks {
    /// `read_marks` on `curated-items.json` in the data folder; an entry that is not a list of text is skipped.
    ///
    /// # Errors
    /// [`Unsupported`] for text Python's `json` reads and Rust does not.
    pub fn read(env: &Env) -> Result<Self, Unsupported> {
        let Some(Value::Object(raw)) = read_state(data_dir(env).as_deref(), "curated-items.json")?
        else {
            return Ok(Self::default());
        };
        let keys = |list: Vec<Value>| -> Option<HashSet<String>> {
            list.into_iter()
                .map(|key| match key {
                    Value::String(key) => Some(key),
                    _ => None,
                })
                .collect()
        };
        Ok(Self(
            raw.into_iter()
                .filter_map(|(folder, list)| match list {
                    Value::Array(list) => Some((folder, keys(list)?)),
                    _ => None,
                })
                .collect(),
        ))
    }

    fn known(&self, folder: &str) -> Option<&HashSet<String>> {
        self.0.get(folder)
    }

    /// The keys `curated-items.json` holds after a pass (`_write_marks`): the covered folders' replaced, each list
    /// sorted.
    #[must_use]
    pub fn after_pass(&self, covered: &[(&str, Vec<String>)]) -> BTreeMap<String, Vec<String>> {
        let mut known: BTreeMap<String, Vec<String>> = self
            .0
            .iter()
            .map(|(folder, keys)| {
                let mut keys: Vec<String> = keys.iter().cloned().collect();
                keys.sort();
                (folder.clone(), keys)
            })
            .collect();
        for (folder, keys) in covered {
            let mut keys = keys.clone();
            keys.sort();
            known.insert((*folder).to_owned(), keys);
        }
        known
    }
}

/// What the "Curation due" count of every folder shares (`_DueScan`).
#[derive(Debug)]
pub struct Scan<'a> {
    pub today: &'a str,
    /// `None` turns the count off.
    pub passes: Option<&'a Passes>,
    pub marks: &'a Marks,
    pub attempts: &'a Attempts,
}

/// A memory folder and what the loader returned for it; the project's memories are marked `from repository`.
#[derive(Debug, Clone, Copy)]
pub struct Folder<'a> {
    pub path: &'a Path,
    pub memories: &'a [Memory],
}

/// The decision items by label, and whether every pair was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub counts: BTreeMap<&'static str, usize>,
    pub complete: bool,
}

fn key_of(folder: &Path) -> Result<String, Unsupported> {
    resolve(folder)
        .to_str()
        .map(str::to_owned)
        .ok_or(Unsupported::new("a folder path that is not UTF-8"))
}

/// `_index_count_due`: adds the items of one folder; `root` is the project's, `None` for the global folder.
fn add(
    due: &mut BTreeMap<&'static str, usize>,
    folder: Folder<'_>,
    root: Option<&Path>,
    scan: &Scan<'_>,
    budget: &mut Budget,
) -> Result<bool, Unsupported> {
    let key = key_of(folder.path)?;
    let project = match root {
        Some(root) => Some(
            project_key(&resolve(root))
                .ok_or(Unsupported::new("a project path that is not UTF-8"))?,
        ),
        None => None,
    };
    let found = decisions(
        folder.memories,
        scan.today,
        Options {
            since: scan
                .passes
                .and_then(|passes| passes.get(&key))
                .map(Since::of_files),
            budget: Some(budget),
            fill: Some(Fill {
                attempts: scan.attempts,
                project_key: project.as_deref(),
                tracked: None,
            }),
        },
    )?;
    let known = scan.marks.known(&key);
    for (item, label) in found.keys() {
        if !known.is_some_and(|known| known.contains(&item)) {
            *due.entry(label).or_insert(0) += 1;
        }
    }
    Ok(found.pairs_checked)
}

/// `_index_due_counts`: the project folder first, then the global one, spending one budget; empty without passes.
///
/// # Errors
/// [`Unsupported`] for a folder path Python hashes and Rust cannot read as text.
pub fn due_counts(
    project: Option<Folder<'_>>,
    global: Option<Folder<'_>>,
    scan: &Scan<'_>,
    budget: &mut Budget,
) -> Result<Due, Unsupported> {
    let mut counts = BTreeMap::new();
    let mut complete = true;
    if scan.passes.is_none() {
        return Ok(Due { counts, complete });
    }
    if let Some(folder) = project {
        let parent = folder.path.parent().map_or(folder.path, |p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        });
        complete = add(&mut counts, folder, Some(parent), scan, budget)? && complete;
    }
    if let Some(folder) = global {
        complete = add(&mut counts, folder, None, scan, budget)? && complete;
    }
    Ok(Due { counts, complete })
}

/// `_index_due_line`: the one line of the session start text, or none; `codex` is `MEM_HOST=codex`.
#[must_use]
pub fn due_line(due: &Due, codex: bool) -> Vec<String> {
    let total: usize = due.counts.values().sum();
    if total == 0 {
        return Vec::new();
    }
    let parts: Vec<String> = LABELS
        .iter()
        .filter_map(|(_, label)| Some(format!("{} {label}", due.counts.get(label)?)))
        .collect();
    let action = if codex {
        "run a curation pass with the memory-curation skill"
    } else {
        "dispatch memory:memory-curator"
    };
    let more = if due.complete { "" } else { "+" };
    let items = if total == 1 { "item" } else { "items" };
    vec![format!(
        "Curation due: {total}{more} {items} ({}); after the current task {action}.",
        parts.join(", ")
    )]
}

#[cfg(test)]
mod tests {
    use super::{Due, due_line};
    use std::collections::BTreeMap;

    fn due(counts: &[(&'static str, usize)], complete: bool) -> Due {
        Due {
            counts: counts.iter().copied().collect::<BTreeMap<_, _>>(),
            complete,
        }
    }

    #[test]
    fn the_line_lists_the_labels_in_the_decision_order() {
        let counts = [
            ("moved, not reviewed", 1),
            ("no short form", 2),
            ("refuted again", 1),
        ];
        assert_eq!(
            due_line(&due(&counts, false), true),
            [
                "Curation due: 4+ items (1 refuted again, 2 no short form, 1 moved, not reviewed); after the current task run a curation pass with the memory-curation skill."
            ]
        );
        assert_eq!(
            due_line(&due(&[("seen often", 1)], true), false),
            [
                "Curation due: 1 item (1 seen often); after the current task dispatch memory:memory-curator."
            ]
        );
        assert_eq!(due_line(&due(&[], false), false), Vec::<String>::new());
    }
}
