//! Mirrors `memory_cli/commands/read.py` (`cmd_find`).
//!
//! `mem find`, native. As `show.rs`: the binary prints only what the Python engine prints, and any other call
//! (a parse error, a store that does not exist, a protocol-pinned session, a topics file or a note
//! whose YAML error Python words) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] find [options]`. `--help` comes from clap.

use super::args::{count, detail, filter_arguments};
use crate::cli::{self, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgMatches, Command};
use mem_core::config::Env;
use mem_core::notes::{self, Filters, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

const DEFAULT_LIMIT: usize = 50;

fn command() -> Command {
    filter_arguments(
        Command::new("find")
            .bin_name("mem find")
            .about("list notes matching all filters")
            .infer_long_args(true)
            .disable_version_flag(true),
    )
    .arg(
        Arg::new("limit")
            .long("limit")
            .value_name("LIMIT")
            .help("print at most N notes (default: 50)"),
    )
    .arg(
        Arg::new("offset")
            .long("offset")
            .value_name("OFFSET")
            .help("skip the first N notes (default: 0)"),
    )
}

/// A call `mem find` prints by itself: the parsed filters and the page asked for.
struct Request {
    matches: ArgMatches,
    limit: usize,
    offset: usize,
}

/// What `mem find WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Step<Request>> {
    let matches = match cli::parse(command(), &cli::plain_words(rest)?) {
        Parsed::Help(error) => return Some(Step::Help(error)),
        Parsed::Matches(matches) => matches,
        Parsed::Defer => return None,
    };
    let limit = count(matches.get_one("limit"), DEFAULT_LIMIT).filter(|n| *n >= 1)?;
    let offset = count(matches.get_one("offset"), 0)?;
    Some(Step::Run(Request {
        matches,
        limit,
        offset,
    }))
}

/// Runs `mem find` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["find"]).or_not_mine()?;
    let env = Env::from_process();
    let Request {
        matches,
        limit,
        offset,
    } = match plan(rest).or_unparsed(&["find"], rest)? {
        Step::Help(error) => return Ok(cli::print_help(&error)),
        Step::Run(request) => request,
    };
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    let text = |id: &str| matches.get_one::<String>(id).map(String::as_str);
    let filters = Filters {
        kind_of_note: text("type"),
        topic: text("topic"),
        kind: text("kind"),
        status: text("status"),
        confidence: text("confidence"),
        level: text("level"),
        superseded: matches.get_flag("superseded"),
    };
    let found = match notes::matching_notes(&root, &filters) {
        Ok(found) => found,
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: cannot find: {message}\n"));
            return Ok(1);
        }
        Err(Stop::Unsupported) => {
            return cli::unported("a store content the loaders do not support");
        }
    };
    for warning in &found.warnings {
        text_mode::write_stderr(&format!("{warning}\n"));
    }
    let total = found.notes.len();
    let start = offset.min(total);
    let page = &found.notes[start..start.saturating_add(limit).min(total)];
    let names = if matches.get_flag("handles") {
        notes::short_handles(&root)
    } else {
        std::collections::HashMap::new()
    };
    let detail = detail(text("detail").unwrap_or("titles"));
    let mut out = String::new();
    for note in page {
        for line in notes::format_hit(note, detail, names.get(&note.rel).map(String::as_str)) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    Ok(cli::finish(
        out.as_bytes(),
        footer(offset, page.len(), total).as_bytes(),
        0,
    ))
}

/// `_page_footer`: where the page ends and how to go on, for stderr.
fn footer(offset: usize, shown: usize, total: usize) -> String {
    if shown > 0 && offset + shown < total {
        format!(
            "-- {}-{} of {total}; next: --offset {} --\n",
            offset + 1,
            offset + shown,
            offset + shown
        )
    } else if shown == 0 && offset > 0 {
        format!("-- offset {offset} is past the {total} matches --\n")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests;
