//! `mem show m:HANDLE` (`commands/read.py`: `_show_memory_handle`, `_memory_block`, `_memory_facts`,
//! `common._locate_memory`, `_memory_handles_by_prefix`): the memory a handle names, as the project, its parents
//! and the global scope hold it, and what is printed for it.
//!
//! The command only reads. What Python prints that this module does not copy (a parent dropped for size or time, a
//! YAML error of a record, a location Python resolves with side effects) is a deferral, answered before anything
//! is printed.

use super::Memory;
use super::search::{
    Bases, Request, load_lists, load_named_list, marks_of, shown_error, shown_path,
};
use super::sightings::{Tally, tallies};
use crate::config::{self, Env};
use crate::py::{squash, strip};
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

const FROM_REPOSITORY: &str = "from repository";
/// The handles an ambiguity message lists.
const AMBIGUOUS_LISTED: usize = 10;

/// What `mem show` of memory handles is asked.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    /// The store folder `--root` names; `None` without one (Python then shows memories only).
    pub store: Option<&'a Path>,
    /// `--project NAME`: the registered project the handles are looked up in, alone.
    pub project: Option<&'a str>,
    /// An ISO date.
    pub today: &'a str,
    /// The arguments: `m:` handles, or bare handles of memories that exist.
    pub args: &'a [String],
    /// The `--section` values.
    pub sections: &'a [String],
}

/// What was printed, and the handles shown (`m:<handle>`) for the usage line.
#[derive(Debug)]
pub struct Shown {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub opened: Vec<String>,
}

/// A memory found by a handle: the label of its list and the memory.
struct Found<'a> {
    label: &'a str,
    memory: &'a Memory,
}

/// `_locate_memory`: the first list that holds the exact handle.
fn locate<'a>(lists: &'a [(String, Vec<Memory>)], handle: &str) -> Option<Found<'a>> {
    lists.iter().find_map(|(label, found)| {
        found
            .iter()
            .find(|m| m.handle == handle)
            .map(|memory| Found { label, memory })
    })
}

/// `_memory_handles_by_prefix`: the sorted handles that start with `prefix`, each once.
fn by_prefix(lists: &[(String, Vec<Memory>)], prefix: &str) -> Vec<String> {
    let mut found: Vec<String> = lists
        .iter()
        .flat_map(|(_, found)| found.iter())
        .filter(|m| m.handle.starts_with(prefix))
        .map(|m| m.handle.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    found.sort();
    found
}

/// `(today - since).days` of two ISO dates.
fn days_between(since: &str, until: &str) -> Option<i32> {
    let since: jiff::civil::Date = since.parse().ok()?;
    let until: jiff::civil::Date = until.parse().ok()?;
    since
        .until((jiff::Unit::Day, until))
        .ok()
        .map(|span| span.get_days())
}

/// `_tally_line`.
pub(super) fn tally_line(number: usize, tally: &Tally, until: &str) -> Option<String> {
    let days = days_between(&tally.since, until)?;
    Some(format!(
        "version {number} since {} ({days} day{}): worked {}, failed {}: {}",
        tally.since,
        if days == 1 { "" } else { "s" },
        tally.worked,
        tally.failed,
        tally.text
    ))
}

/// `_memory_facts`.
fn facts(memory: &Memory, repository: bool) -> String {
    let mut parts = vec![
        format!("kind: {}", memory.kind),
        format!("observed {}", memory.observed),
        format!("status {}", memory.status),
        format!("created {}", memory.created.as_deref().unwrap_or("undated")),
    ];
    if let Some(end) = &memory.valid_until {
        parts.push(format!("valid until {end}"));
    }
    if let Some(context) = memory.context.as_deref().filter(|c| !c.is_empty()) {
        parts.push(format!("context: {context}"));
    }
    if repository {
        parts.push(FROM_REPOSITORY.to_owned());
    }
    parts.join(" \u{b7} ")
}

/// `move.moved_project`.
fn moved_project(reference: &str) -> &str {
    reference.rsplit_once('/').map_or("", |(head, _)| head)
}

/// `_memory_tail_lines`: what shortened it, why triage held it, its topic and load, and where a `mem move` took it
/// or brought it from.
fn tail_lines(memory: &Memory) -> Vec<String> {
    let fields = [
        ("short_by", memory.short_by.map(str::to_owned)),
        ("held at triage", memory.triage_reason.clone()),
        ("topic", memory.topic.clone()),
        ("load", memory.load.map(str::to_owned)),
    ];
    let mut lines: Vec<String> = fields
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|v| !v.is_empty())
                .map(|v| format!("{label}: {v}"))
        })
        .collect();
    let moved_to = memory.moved_to.as_deref().filter(|m| !m.is_empty());
    let moved_from = memory.moved_from.as_deref().filter(|m| !m.is_empty());
    if let (Some(to), Some(from), "forgotten") = (moved_to, moved_from, memory.status)
        && moved_project(to) == moved_project(from)
    {
        lines.push(format!(
            "move undone: the memory is back in {}",
            moved_project(to)
        ));
        return lines;
    }
    for (label, value) in [("moved to", moved_to), ("moved from", moved_from)] {
        if let Some(value) = value {
            lines.push(format!("{label}: {value}"));
        }
    }
    lines
}

/// `_memory_block`: the header, the facts, the versions, the claim and the body.
fn block(
    memory: &Memory,
    sections: &[String],
    label: Option<&str>,
    (repository, today): (bool, &str),
) -> Option<String> {
    let mut out = vec![
        format!(
            "== m:{} ({})",
            memory.handle,
            label.unwrap_or_else(|| memory.scope.name())
        ),
        facts(memory, repository),
    ];
    if !memory.sources.is_empty() {
        out.push(format!("sources: {}", memory.sources.join(", ")));
    }
    if let Some(short) = memory.short.as_deref().filter(|s| !s.is_empty()) {
        out.push(format!("short: {short}"));
    }
    let found = tallies(memory);
    for (at, tally) in found.iter().enumerate() {
        let until = found.get(at + 1).map_or(today, |next| next.since.as_str());
        out.push(tally_line(at + 1, tally, until)?);
    }
    out.extend(tail_lines(memory));
    out.extend([String::new(), "## Claim".to_owned(), squash(&memory.claim)]);
    let only_conclusion = sections
        .iter()
        .any(|s| strip(s).eq_ignore_ascii_case("conclusion"));
    if !only_conclusion && !strip(&memory.body).is_empty() {
        out.extend([String::new(), memory.body.trim_end_matches('\n').to_owned()]);
    }
    Some(out.join("\n"))
}

/// Whether Python marks this record of a parent project `from repository` (git tracks it).
fn repository_mark(memory: &Memory) -> Option<bool> {
    let folder = memory.path.as_deref()?.parent()?;
    let in_repository = folder
        .file_name()
        .is_some_and(|name| name == super::PROJECT_DIR);
    let marks = marks_of(folder.parent()?, in_repository);
    Some(marks.marks(&memory.handle))
}

/// `_find_memory` of each argument as written: whether a memory holds exactly that handle. `Err` names why Python
/// must answer.
///
/// # Errors
/// The reason for the deferral.
pub fn found(call: &Call) -> Result<Vec<bool>, String> {
    let loaded = loaded_lists(call)?;
    Ok(call
        .args
        .iter()
        .map(|arg| locate(&loaded.lists, arg).is_some())
        .collect())
}

/// The lists a handle is looked up in; `Err` names why Python must answer.
fn loaded_lists(call: &Call) -> Result<super::search::Lists, String> {
    let request = Request {
        cwd: Some(call.cwd),
        env: call.env,
        sandboxed: call.sandboxed,
        store: call.store,
        children: false,
        exclude: &HashSet::new(),
        others: &[],
        clock: Instant::now,
    };
    let loaded = match call.project {
        Some(name) => load_named_list(&request, name),
        None => load_lists(&request),
    }
    .map_err(|e| e.0.into_owned())?;
    if loaded.dropped.is_empty() {
        Ok(loaded)
    } else {
        Err("a parent project dropped for size or time".to_owned())
    }
}

/// Answers `mem show m:HANDLE...`; `Err` names why Python must (nothing is printed or written then).
///
/// # Errors
/// The reason for the deferral.
pub fn show(call: &Call) -> Result<Shown, String> {
    if call.sections.iter().any(|section| !section.is_ascii()) {
        return Err("a section name Python case-folds".to_owned());
    }
    let loaded = loaded_lists(call)?;
    let mut shown = Shown {
        stdout: String::new(),
        stderr: String::new(),
        code: 0,
        opened: Vec::new(),
    };
    let mut blocks = Vec::new();
    let mut err: Vec<String> = Vec::new();
    for arg in call.args {
        let handle = arg.strip_prefix("m:").unwrap_or(arg);
        let mut located = locate(&loaded.lists, handle);
        if located.is_none() && !handle.is_empty() {
            let candidates = by_prefix(&loaded.lists, handle);
            if candidates.len() > 1 {
                err.push(format!(
                    "ambiguous: {arg} matches {} memories:",
                    candidates.len()
                ));
                for candidate in candidates.iter().take(AMBIGUOUS_LISTED) {
                    err.push(format!("m:{candidate}"));
                }
                shown.code = 1;
                continue;
            }
            located = candidates
                .first()
                .and_then(|only| locate(&loaded.lists, only));
        }
        let Some(Found { label, memory }) = located else {
            err.push(format!(
                "mem: no memory {arg}; find it with: mem search \"<words>\""
            ));
            shown.code = 1;
            continue;
        };
        if let Some(error) = &memory.error {
            if error.starts_with("YAMLError:") {
                return Err("a YAML error Python words itself".to_owned());
            }
            let path = memory.path.as_deref().ok_or("a record without a path")?;
            let store = config::resolve_store(None, call.env).map_err(|_| "no store")?;
            let home = config::expand_user("~", call.env).map_err(|_| "no home")?;
            let bases = Bases {
                project: loaded.project.as_deref(),
                store: store.as_deref(),
                home: Some(&home),
            };
            err.push(format!(
                "mem: skipped {}: {}",
                shown_path(path, &bases),
                shown_error(error)
            ));
            shown.code = 1;
            continue;
        }
        let parent = label.starts_with("parent:");
        // a named project that is a parent of this one keeps a parent's marks, without a parent's label
        let marked = parent || !loaded.parents_asked.is_empty();
        let repository = marked && repository_mark(memory).ok_or("a parent record's folder")?;
        let text = block(
            memory,
            call.sections,
            parent.then_some(label),
            (repository, call.today),
        )
        .ok_or("a version date Python reads differently")?;
        blocks.push(text);
        // another project's handle is not logged: it could name a different memory here
        if call.project.is_none() {
            shown.opened.push(format!("m:{}", memory.handle));
        }
    }
    shown.stderr = err.iter().flat_map(|line| [line.as_str(), "\n"]).collect();
    if !blocks.is_empty() {
        shown.stdout = format!("{}\n", blocks.join("\n\n"));
    }
    Ok(shown)
}

#[cfg(test)]
mod tests {
    use super::{block, days_between, tail_lines};
    use crate::memories::{Memory, Scope};

    fn memory() -> Memory {
        let mut memory = Memory::base(Scope::Project, "h");
        memory.claim = "A  claim".to_owned();
        memory.created = Some("2026-11-01".to_owned());
        memory
    }

    #[test]
    fn days_count_whole_days_and_may_be_negative() {
        assert_eq!(days_between("2026-12-05", "2026-12-06"), Some(1));
        assert_eq!(days_between("2026-12-07", "2026-12-06"), Some(-1));
        assert_eq!(days_between("nope", "2026-12-06"), None);
    }

    #[test]
    fn a_forgotten_copy_moved_back_reads_as_an_undone_move() {
        let mut moved = memory();
        moved.moved_to = Some("../a/h".to_owned());
        moved.moved_from = Some("../a/h".to_owned());
        assert_eq!(tail_lines(&moved).len(), 2);
        moved.status = "forgotten";
        assert_eq!(
            tail_lines(&moved),
            ["move undone: the memory is back in ../a"]
        );
    }

    #[test]
    fn the_body_is_left_out_for_the_conclusion_section_and_the_claim_is_squashed() {
        let mut shown = memory();
        shown.body = "Text\n\n".to_owned();
        let at =
            |sections: &[String]| block(&shown, sections, None, (false, "2026-12-06")).unwrap();
        assert!(at(&[]).ends_with("## Claim\nA claim\n\nText"));
        assert!(at(&[" Conclusion ".to_owned()]).ends_with("## Claim\nA claim"));
    }
}
