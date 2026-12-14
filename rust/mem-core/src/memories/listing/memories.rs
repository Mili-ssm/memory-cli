//! `mem memories` (`cmd_memories`, `_print_memories` and what they call).

use super::super::command::scope;
use super::super::project_link::stored_folder;
use super::super::search::{Folders, forget_after_of, status_label, unconfirmed};
use super::super::{
    Memory, Outcome, Scope, defer_byte_exact, defer_unported, done, load_memories, quarantined,
};
use super::no_read_errors;
use crate::config::{Env, resolve_store};
use crate::py::textwrap::fill;
use crate::py::{shlex_quote as quoted, squash};
use std::cmp::Reverse;
use std::path::{Path, PathBuf};

/// `_DEFAULT_PAGE`: memories a listing prints without `--limit` or `--kind` (`--names` and `--limit 0` print all).
const DEFAULT_PAGE: usize = 50;

/// The memories a call lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// The project's own (the default).
    Project,
    Global,
    All,
    /// The registered project with this name.
    Named(String),
}

/// The options of `mem memories` this port answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub which: Which,
    pub kind: Option<String>,
    pub dead: bool,
    /// `--quarantine`: only the global lessons not yet established.
    pub quarantine: bool,
    pub shape: Shape,
    pub limit: Option<usize>,
    pub offset: usize,
}

/// How the memories print.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shape {
    pub names: bool,
    pub pretty: bool,
    pub full: bool,
}

/// What a call needs: the environment, the working folder, the store when it is a folder, and the day.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
    /// The width `--pretty --full` wraps claims to (`shutil.get_terminal_size`); `None` when it is not known here.
    pub columns: Option<usize>,
    pub options: &'a Options,
}

/// `_stored_link` for a name the registry lacks: the folder of the live link of the store with that slug or alias,
/// else the refusal `_other_projects` prints.
fn linked_folder(env: &Env, name: &str) -> Result<PathBuf, Outcome> {
    let Ok(store) = resolve_store(None, env) else {
        return defer_unported("a store path Python expands differently");
    };
    let found = match store.filter(|folder| folder.is_dir()) {
        Some(store) => stored_folder(&store, name).or_else(|()| {
            defer_unported("a link or a name this port does not read as Python does")
        })?,
        None => None,
    };
    found.ok_or_else(|| {
        done(
            String::new(),
            format!("mem: no project named {name} (see mem projects list)\n"),
            2,
        )
    })
}

/// The memories of the asked scope, loaded.
fn load(call: &Call<'_>) -> Result<Vec<Memory>, Outcome> {
    let loaded = match &call.options.which {
        Which::Named(name) => {
            let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
                return defer_unported("a location Python resolves with side effects");
            };
            let Ok(registered) = folders.registered_folder(name) else {
                return defer_unported("a registry of projects Python words itself");
            };
            let folder = match registered {
                Some(folder) => folder,
                None => linked_folder(call.env, name)?,
            };
            if !folder.is_dir() {
                return defer_byte_exact(
                    "a project folder that is missing: Python words the error",
                );
            }
            load_memories(&folder, Scope::Project)
        }
        which => {
            let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
            let (project, global) = (scopes.project, scopes.global);
            match which {
                Which::Project => project,
                Which::Global => global,
                _ => project.into_iter().chain(global).collect(),
            }
        }
    };
    no_read_errors(&loaded)?;
    Ok(loaded)
}

/// `_loaded` for `--all` reads both scopes before it filters, so an error in either is Python's to print.
fn listed<'a>(loaded: &'a [Memory], options: &Options, today: &str) -> Vec<&'a Memory> {
    let mut shown: Vec<&Memory> = loaded
        .iter()
        .filter(|m| {
            options.kind.as_deref().is_none_or(|kind| m.kind == kind)
                && (options.dead
                    || m.is_live(today)
                    || (options.quarantine && m.status == "active"))
                && quarantined(m) == options.quarantine
        })
        .collect();
    shown.sort_by(|a, b| {
        let key = |m: &Memory| {
            (
                m.kind != "state",
                Reverse(m.created.clone().unwrap_or_else(|| "0001-01-01".to_owned())),
            )
        };
        key(a).cmp(&key(b)).then_with(|| a.handle.cmp(&b.handle))
    });
    shown
}

/// `memory_lifetimes(...).forget_after`, read only for a record whose end is past.
fn forget_after(call: &Call<'_>, m: &Memory) -> Option<i64> {
    let past = m.status == "active" && m.valid_until.as_deref().is_some_and(|end| end < call.today);
    if past {
        forget_after_of(call.env, call.store, m)
    } else {
        None
    }
}

/// The claim of a `--full` entry: wrapped to the terminal under `--pretty` (`textwrap.fill`).
fn claim_text(call: &Call<'_>, m: &Memory) -> Result<String, Outcome> {
    let claim = squash(&m.claim);
    if !call.options.shape.pretty {
        return Ok(claim);
    }
    let Some(width) = call.columns else {
        return defer_unported("a terminal width Python reads from the terminal");
    };
    fill(&claim, width).map_or_else(
        || defer_unported("a claim wider than the terminal that textwrap breaks at a hyphen or cuts at a full line"),
        Ok,
    )
}

fn entry(call: &Call<'_>, m: &Memory) -> Result<String, Outcome> {
    let dead = status_label(m, call.today, forget_after(call, m))
        .map_or_else(String::new, |label| format!(" \u{b7} {label}"));
    let topic = m
        .topic
        .as_deref()
        .filter(|t| !t.is_empty())
        .map_or_else(String::new, |t| format!(" \u{b7} topic: {t}"));
    let created = m.created.as_deref().unwrap_or("undated");
    let quarantine = if call.options.quarantine {
        " \u{b7} quarantine"
    } else {
        ""
    };
    Ok(format!(
        "### m:{}\n{}{topic} \u{b7} observed {} \u{b7} {created}{}{quarantine}{dead}\n\n{}",
        m.handle,
        m.kind,
        m.observed,
        unconfirmed(m, false).replace(", ", " \u{b7} "),
        claim_text(call, m)?,
    ))
}

fn body(call: &Call<'_>, items: &[&Memory]) -> Result<String, Outcome> {
    let options = call.options;
    let lines = items
        .iter()
        .map(|m| {
            Ok(if options.shape.names {
                format!(
                    "{}m:{}",
                    if options.shape.pretty { "- " } else { "" },
                    m.handle
                )
            } else if options.shape.full {
                entry(call, m)?
            } else {
                super::super::search::memory_line(m, call.today, forget_after(call, m), false)
            })
        })
        .collect::<Result<Vec<String>, Outcome>>()?;
    Ok(lines.join(if options.shape.full && !options.shape.names {
        "\n\n"
    } else {
        "\n"
    }))
}

/// `_memories_groups`: topic groups by count descending then name; the no-topic group last.
fn groups<'a>(shown: &[&'a Memory]) -> Vec<(String, Vec<&'a Memory>)> {
    let mut named: Vec<(String, Vec<&Memory>)> = Vec::new();
    let mut bare: Vec<&Memory> = Vec::new();
    for m in shown {
        match m.topic.as_deref().filter(|t| !t.is_empty()) {
            Some(topic) => match named.iter_mut().find(|(name, _)| name == topic) {
                Some((_, group)) => group.push(m),
                None => named.push((topic.to_owned(), vec![m])),
            },
            None => bare.push(m),
        }
    }
    named.sort_by(|(na, a), (nb, b)| {
        b.len()
            .cmp(&a.len())
            .then_with(|| crate::files::code_points(na).cmp(crate::files::code_points(nb)))
    });
    if !bare.is_empty() {
        named.push(("no topic".to_owned(), bare));
    }
    named
}

fn footer(shown: &[&Memory]) -> String {
    if shown.is_empty() {
        return "0 memories".to_owned();
    }
    let mut topics: Vec<&str> = shown
        .iter()
        .filter_map(|m| m.topic.as_deref().filter(|t| !t.is_empty()))
        .collect();
    topics.sort_unstable();
    topics.dedup();
    let bare = shown
        .iter()
        .filter(|m| m.topic.as_deref().is_none_or(str::is_empty))
        .count();
    let memories = if shown.len() == 1 {
        "1 memory".to_owned()
    } else {
        format!("{} memories", shown.len())
    };
    format!(
        "{memories} \u{b7} {} {}{}",
        topics.len(),
        if topics.len() == 1 { "topic" } else { "topics" },
        if bare > 0 {
            format!(" ({bare} without topic)")
        } else {
            String::new()
        },
    )
}

/// `_continue_command`: the call that prints the next page.
fn continue_command(options: &Options, end: usize) -> String {
    let mut words = vec!["mem".to_owned(), "memories".to_owned()];
    if let Which::Named(name) = &options.which {
        words.extend(["--project".to_owned(), quoted(name)]);
    }
    let flags = [
        ("--global", options.which == Which::Global),
        ("--all", options.which == Which::All),
        ("--dead", options.dead),
        ("--quarantine", options.quarantine),
        ("--names", options.shape.names),
        ("--pretty", options.shape.pretty),
        ("--full", options.shape.full),
    ];
    words.extend(
        flags
            .iter()
            .filter(|(_, on)| *on)
            .map(|(f, _)| (*f).to_owned()),
    );
    if let Some(kind) = &options.kind {
        words.extend(["--kind".to_owned(), quoted(kind)]);
    }
    if let Some(limit) = options.limit.filter(|n| *n > 0) {
        words.extend(["--limit".to_owned(), limit.to_string()]);
    }
    words.extend(["--offset".to_owned(), end.to_string()]);
    words.join(" ")
}

fn more_line(options: &Options, left: usize, end: usize) -> String {
    let noun = if left == 1 { "memory" } else { "memories" };
    let names = if options.limit.is_none() && !options.shape.names {
        "--names lists them all by handle; "
    } else {
        ""
    };
    format!(
        "-- {left} more {noun}; {names}continue with: {}",
        continue_command(options, end)
    )
}

/// `_page_size`: `None` prints them all.
fn page_size(options: &Options) -> Option<usize> {
    match options.limit {
        None if options.shape.names || options.kind.is_some() => None,
        None => Some(DEFAULT_PAGE),
        Some(0) => None,
        Some(n) => Some(n),
    }
}

/// `_print_memories`: the listing text of the matched memories.
fn text(call: &Call<'_>, matched: &[&Memory]) -> Result<String, Outcome> {
    let options = call.options;
    let end = page_size(options).map_or(matched.len(), |size| options.offset.saturating_add(size));
    let shown = &matched[options.offset.min(matched.len())..end.min(matched.len())];
    let mut out = String::new();
    if !shown.is_empty() {
        let listing = if options.shape.pretty {
            let mut sections = Vec::new();
            for (topic, items) in groups(shown) {
                sections.push(format!(
                    "## {topic} ({})\n\n{}",
                    items.len(),
                    body(call, &items)?
                ));
            }
            sections.join("\n\n")
        } else {
            body(call, shown)?
        };
        out.push_str(&listing);
        out.push_str("\n\n");
    }
    if end < matched.len() {
        out.push_str(&more_line(options, matched.len() - end, end));
        out.push('\n');
    }
    out.push_str(&footer(shown));
    out.push('\n');
    Ok(out)
}

/// Runs `mem memories`: the listing, or the reason Python must answer.
#[must_use]
pub fn memories(call: &Call<'_>) -> Outcome {
    match load(call) {
        Ok(loaded) => match text(call, &listed(&loaded, call.options, call.today)) {
            Ok(listing) => done(listing, String::new(), 0),
            Err(outcome) => outcome,
        },
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests;
