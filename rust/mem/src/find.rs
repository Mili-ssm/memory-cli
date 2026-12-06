//! `mem find`, native. As `show.rs`: the binary prints only what the Python engine prints, and any other call
//! (a parse error, a store that does not exist, a sandboxed or protocol-pinned session, a topics file or a note
//! whose YAML error Python words) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] find [options]`. `--help` comes from clap.

use crate::cli::{self, BROKEN_PIPE};
use clap::{Arg, ArgAction, Command, builder::PossibleValuesParser, error::ErrorKind};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Detail, Filters, Stop};
use std::ffi::OsString;
use std::io::Write;

const DEFAULT_LIMIT: usize = 50;

fn choice(name: &'static str, label: &'static str, values: &'static [&'static str]) -> Arg {
    Arg::new(name)
        .long(name)
        .value_name(label)
        .value_parser(PossibleValuesParser::new(values))
}

/// The note filters and the output options `find` and `search` share, in the order argparse lists them.
pub(crate) fn filter_arguments(command: Command) -> Command {
    command
        .arg(choice("type", "TYPE", &["literature", "knowledge", "research"]))
        .arg(Arg::new("topic").long("topic").value_name("TOPIC"))
        .arg(choice("kind", "KIND",
            &["paper", "book", "article", "web", "talk", "repo", "dataset"],
        ))
        .arg(choice("status", "STATUS",
            &["idea", "active", "paused", "done", "abandoned"],
        ))
        .arg(choice("confidence", "CONFIDENCE", &["high", "medium", "low"]))
        .arg(choice("level", "LEVEL",
            &[
                "basic",
                "beginner",
                "intermediate",
                "advanced",
                "expert",
                "niche",
            ],
        ))
        .arg(
            Arg::new("superseded")
                .long("superseded")
                .action(ArgAction::SetTrue)
                .help("also list notes that a unified note replaced"),
        )
        .arg(
            Arg::new("handles")
                .long("handles")
                .action(ArgAction::SetTrue)
                .help("print a short handle in place of each path (accepted wherever a note is named)"),
        )
        .arg(
            choice("detail", "DETAIL",
                &["paths", "titles", "facts", "snippet", "summary"],
            )
            .default_value("titles")
            .help("per result: path only, title, key facts, a matching line, or the lead section"),
        )
}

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

/// A count as argparse's `int()` takes it, in the plain form only (ASCII digits); `None` for anything else, which
/// Python judges (a sign, spaces, underscores, other scripts' digits, a number past the machine's range).
pub(crate) fn count(text: Option<&String>, default: usize) -> Option<usize> {
    match text {
        None => Some(default),
        Some(t) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => t.parse().ok(),
        Some(_) => None,
    }
}

pub(crate) fn detail(name: &str) -> Detail {
    match name {
        "paths" => Detail::Paths,
        "facts" => Detail::Facts,
        "snippet" => Detail::Snippet,
        "summary" => Detail::Summary,
        _ => Detail::Titles,
    }
}

/// Runs `mem find` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["find"])?;
    let env = Env::from_process();
    if cli::deferred_to_python(&env) || rest.iter().any(|a| a.to_str().is_none() || a == "--") {
        return None;
    }
    let words = std::iter::once(OsString::from("mem find")).chain(rest.iter().cloned());
    let matches = match command().try_get_matches_from(words) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::DisplayHelp => {
            let _ = error.print();
            return Some(0);
        }
        // Any other parse error is argparse's to word and exit with: Python prints it
        Err(_) => return None,
    };
    let limit = count(matches.get_one("limit"), DEFAULT_LIMIT).filter(|n| *n >= 1)?;
    let offset = count(matches.get_one("offset"), 0)?;
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() {
        return None;
    }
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
            eprintln!("mem: cannot find: {message}");
            return Some(1);
        }
        Err(Stop::Unsupported) => return None,
    };
    for warning in &found.warnings {
        eprintln!("{warning}");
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
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(out.as_bytes())
        .and_then(|()| stdout.flush())
        .is_err()
    {
        return Some(BROKEN_PIPE);
    }
    footer(offset, page.len(), total);
    Some(0)
}

/// `_page_footer`: where the page ends and how to go on, on stderr.
fn footer(offset: usize, shown: usize, total: usize) {
    if shown > 0 && offset + shown < total {
        eprintln!(
            "-- {}-{} of {total}; next: --offset {} --",
            offset + 1,
            offset + shown,
            offset + shown
        );
    } else if shown == 0 && offset > 0 {
        eprintln!("-- offset {offset} is past the {total} matches --");
    }
}

#[cfg(test)]
mod tests;
