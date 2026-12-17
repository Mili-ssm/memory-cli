//! Mirrors `memory_cli/commands/read.py` (`cmd_search`).
//!
//! `mem search`, native for what a session uses most: the query and `--also`, paging, `--scope`, `--detail`,
//! `--deep`, `--all-notes`, `--all-memories`, `--children`, `--project`, `--all-projects`, `--links`, `--handles` and the note filters. As `find.rs`: the
//! binary prints only what the Python engine prints, and any other call hands over to `mem-py` unchanged.
//!
//! Left to Python, by design: a project asked for with `--project` that the registry does not hold, one that is a
//! parent of this project (it keeps the parent's marks), or a registry that names a project twice; a parse error, an abbreviated option or a `--` that is not `[options] -- QUERY` (a `--` after an option
//! that wants a value, a second `--`, words after the query, no query: argparse words and reads those its own way); a query
//! without words, `--links` with `--offset`; a store that is not a folder (a memories-only search runs without one); a protocol-pinned session;
//! whatever the loaders of `mem-core` return `Unsupported` for (a linked project Python would write, a note with a
//! YAML error PyYAML words, a parent dropped for size, a parent or child record that git tracks and Python marks
//! `from repository`); a skipped memory file with a YAML error (byte-exact: PyYAML words it; unported for a tag
//! PyYAML builds and this port refuses).
//!
//! The command line is `mem [--root ROOT] search QUERY [options]`. `--help` comes from clap. Every line is gathered
//! before any is written, so a call that turns out to need Python has printed nothing.

mod run;

use super::args::{count, detail, filter_arguments};
use crate::cli::{self, BROKEN_PIPE, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, ArgMatches, Command, builder::PossibleValuesParser};
use mem_core::config::Env;
use mem_core::memories::tokenize;
use mem_core::notes::Detail;
use mem_core::platform::text_mode;
use mem_core::usage;
use run::Stream;
use std::ffi::OsString;
use std::io::Write;

const NOTE_LIMIT: usize = 10;

/// The options that take no value: after one of these a `--` starts the query; after any other option argparse
/// reads the `--` its own way.
const SWITCHES: [&str; 8] = [
    "--links",
    "--deep",
    "--all-memories",
    "--all-notes",
    "--all-projects",
    "--children",
    "--superseded",
    "--handles",
];

/// Every long option of the argparse parser: an argument that starts with a dash and is none of these is argparse's
/// to read (an abbreviation, a negative number, a typo).
const KNOWN_FLAGS: [&str; 21] = [
    "--limit",
    "--offset",
    "--also",
    "--links",
    "--scope",
    "--deep",
    "--all-memories",
    "--all-notes",
    "--project",
    "--all-projects",
    "--children",
    "--type",
    "--topic",
    "--kind",
    "--status",
    "--confidence",
    "--level",
    "--superseded",
    "--handles",
    "--detail",
    "--help",
];

fn command() -> Command {
    let limit_help = format!(
        "print at most N notes (default: {NOTE_LIMIT}); with --scope memories, at most N memories per scope (default: {} per scope)",
        run::MEMORY_CAP
    );
    filter_arguments(
        Command::new("search")
            .bin_name("mem search")
            .about("rank notes by BM25 relevance to a query")
            .disable_version_flag(true)
            .arg(Arg::new("query").required(true))
            .arg(
                Arg::new("limit")
                    .long("limit")
                    .value_name("LIMIT")
                    .help(limit_help),
            )
            .arg(
                Arg::new("offset")
                    .long("offset")
                    .value_name("OFFSET")
                    .help("skip the first N results (default: 0)"),
            )
            .arg(
                Arg::new("also")
                    .long("also")
                    .value_name("QUERY")
                    .action(ArgAction::Append)
                    .help("another query over the same corpus (repeatable); each list is headed `== <query> ==` and the note cut-off applies to each query (--all-notes shows all)"),
            )
            .arg(
                Arg::new("links")
                    .long("links")
                    .action(ArgAction::SetTrue)
                    .help("also list up to 10 notes linked to or from the first 10 printed results"),
            )
            .arg(
                Arg::new("scope")
                    .long("scope")
                    .value_name("SCOPE")
                    .value_parser(PossibleValuesParser::new(["all", "notes", "memories"]))
                    .default_value("all")
                    .help("what to search: notes and memories (default), only notes, only memories"),
            )
            .arg(
                Arg::new("deep")
                    .long("deep")
                    .action(ArgAction::SetTrue)
                    .help("also rank source notes and investigations, and list syntheses (default: knowledge notes and memories)"),
            )
            .arg(
                Arg::new("all-memories")
                    .long("all-memories")
                    .action(ArgAction::SetTrue)
                    .help("also match refuted, superseded, cold and forgotten memories"),
            )
            .arg(
                Arg::new("all-notes")
                    .long("all-notes")
                    .action(ArgAction::SetTrue)
                    .help("also list notes scoring under half the top note's score (hidden by default; a line after the results says how many)"),
            )
            .arg(
                Arg::new("project")
                    .long("project")
                    .value_name("NAME")
                    .action(ArgAction::Append)
                    .help("also search this registered project's memories (repeatable; see mem projects list)"),
            )
            .arg(
                Arg::new("all-projects")
                    .long("all-projects")
                    .action(ArgAction::SetTrue)
                    .help("also search the memories of every registered project but the current one"),
            )
            .arg(
                Arg::new("children")
                    .long("children")
                    .action(ArgAction::SetTrue)
                    .help("also search the memories of the projects inside this one (see mem projects children)"),
            ),
    )
}

/// What to search: notes and memories, only notes, only memories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Where {
    All,
    Notes,
    Memories,
}

/// A `mem search` call as the native path reads it.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per command line flag"
)]
pub(crate) struct Options {
    pub(crate) queries: Vec<String>,
    /// `--also` was given: each query is headed and the footer is left out.
    pub(crate) also: bool,
    pub(crate) limit: usize,
    /// `--limit` as typed, which also sets the memories shown per scope under `--scope memories`.
    pub(crate) asked_limit: Option<usize>,
    pub(crate) offset: usize,
    pub(crate) links: bool,
    pub(crate) scope: Where,
    pub(crate) all_memories: bool,
    pub(crate) all_notes: bool,
    pub(crate) children: bool,
    /// `--project` names, in the order given.
    pub(crate) projects: Vec<String>,
    pub(crate) all_projects: bool,
    /// `--deep`: notes of every type, and the syntheses.
    pub(crate) deep: bool,
    pub(crate) handles: bool,
    pub(crate) detail_name: String,
    pub(crate) detail: Detail,
    /// `--type`, `--topic`, `--kind`, `--status`, `--confidence`, `--level` in the order the usage log lists them.
    pub(crate) filters: [(&'static str, Option<String>); 6],
    pub(crate) superseded: bool,
}

impl Options {
    /// `None` for what Python must answer: a flag left to it, or a number it reads differently.
    fn from_matches(matches: &ArgMatches) -> Option<Self> {
        let flag = |id: &str| matches.get_flag(id);
        let text = |id: &str| matches.get_one::<String>(id).cloned();
        let asked_limit = match matches.get_one::<String>("limit") {
            None => None,
            some => Some(count(some, NOTE_LIMIT).filter(|n| *n >= 1)?),
        };
        let offset = count(matches.get_one("offset"), 0)?;
        let queries: Vec<String> = std::iter::once(text("query")?)
            .chain(
                matches
                    .get_many::<String>("also")
                    .into_iter()
                    .flatten()
                    .cloned(),
            )
            .collect();
        let scope = match text("scope")?.as_str() {
            "notes" => Where::Notes,
            "memories" => Where::Memories,
            _ => Where::All,
        };
        let detail_name = text("detail")?;
        let filters = ["type", "topic", "kind", "status", "confidence", "level"]
            .map(|name| (name, text(name)));
        Some(Self {
            also: queries.len() > 1,
            queries,
            limit: asked_limit.unwrap_or(NOTE_LIMIT),
            asked_limit,
            offset,
            links: flag("links"),
            scope,
            all_memories: flag("all-memories"),
            all_notes: flag("all-notes"),
            children: flag("children"),
            projects: matches
                .get_many::<String>("project")
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            all_projects: flag("all-projects"),
            deep: flag("deep"),
            handles: flag("handles"),
            detail: detail(&detail_name),
            detail_name,
            filters,
            superseded: flag("superseded"),
        })
    }

    /// What Python's `_search_check_args` refuses (a usage error, once the store is resolved), else `None`.
    fn refusal(&self) -> Option<&'static str> {
        if !self.queries.iter().all(|q| !tokenize(q).is_empty()) {
            return Some("query has no searchable words: use letters or digits");
        }
        (self.links && self.offset != 0).then_some("--offset cannot be used with --links")
    }

    /// The value of a filter by its flag name.
    pub(crate) fn filter(&self, name: &str) -> Option<&str> {
        self.filters
            .iter()
            .find(|(flag, _)| *flag == name)
            .and_then(|(_, value)| value.as_deref())
    }
}

/// What `mem search WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Step<Options>> {
    let mut words = Vec::with_capacity(rest.len());
    let mut after_dashes = 0;
    for word in rest {
        let word = word.to_str()?;
        if words.contains(&"--") {
            // everything after the first `--` is positional for argparse; only the one query is native
            after_dashes += 1;
            words.push(word);
            continue;
        }
        let name = word.split('=').next().unwrap_or(word);
        let dashes = word == "--";
        // `--` after an option that wants a value is argparse's to read
        let after_value = dashes
            && words.last().is_some_and(|last| {
                last.starts_with("--") && !last.contains('=') && !SWITCHES.contains(last)
            });
        if after_value
            || (!dashes && word.starts_with('-') && word != "-h" && !KNOWN_FLAGS.contains(&name))
        {
            return None;
        }
        words.push(word);
    }
    if words.contains(&"--")
        && (after_dashes != 1 || words.iter().filter(|w| **w == "--").count() != 1)
    {
        return None;
    }
    match cli::parse(command(), &words) {
        Parsed::Help(error) => Some(Step::Help(error)),
        Parsed::Matches(matches) => Options::from_matches(&matches).map(Step::Run),
        Parsed::Defer => None,
    }
}

/// Runs `mem search` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["search"]).or_not_mine()?;
    let env = Env::from_process();
    let options = match plan(rest).or_unparsed(&["search"], rest)? {
        Step::Help(error) => return Ok(cli::print_help(&error)),
        Step::Run(options) => options,
    };
    // `--all-projects` and `--project` are off in a sandboxed session, before any store is looked up (`sandbox_refusal`)
    let asked = [
        ("all_projects", if options.all_projects { "1" } else { "" }),
        (
            "project",
            if options.projects.is_empty() { "" } else { "1" },
        ),
    ];
    if let Err(done) = cli::sandbox_gate(&env, "search", &asked) {
        return done;
    }
    let root = cli::resolve_store(root_arg, &env)?;
    // `_memories_need_no_store`: a memories-only search runs without a store folder; any other call needs one
    let store = match root.as_deref() {
        Some(folder) if folder.is_dir() => Some(folder),
        _ if options.scope == Where::Memories => None,
        None => return cli::refuse_no_store(&env),
        Some(folder) => return cli::refuse_store_path(folder),
    };
    if let Some(message) = options.refusal() {
        return Ok(cli::usage_refusal(message));
    }
    let done = run::execute(&options, store, &env)?;
    // Unlike `cli::emit`, stdout and stderr keep the order the lines were produced in, and only a closed stdout fails.
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    for (stream, text) in &done.events {
        let written = match stream {
            Stream::Out => stdout.write_all(&text_mode::native(text.as_bytes())),
            Stream::Err => stdout
                .flush()
                .and_then(|()| stderr.write_all(&text_mode::native(text.as_bytes()))),
        };
        if written.is_err() && *stream == Stream::Out {
            return Ok(BROKEN_PIPE);
        }
    }
    if stdout.flush().is_err() {
        return Ok(BROKEN_PIPE);
    }
    let cwd = std::env::current_dir().ok();
    for entry in &done.log {
        usage::log_usage(store, entry, &env, &usage::utc_stamp(&env), cwd.as_deref());
    }
    Ok(done.code)
}

#[cfg(test)]
mod tests;
