//! `mem show` (alias `read`) for notes, native. The binary handles the call only when it can print exactly what
//! the Python engine prints; any other call (a handle of a memory, a synthesis or a project, a store that does not
//! exist, `--project`, a sandboxed or protocol-pinned session) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] show [options] PATH...`. `--help` comes from clap; a parse error is left to `mem-py`, so argparse words it.

use clap::{Arg, ArgAction, Command, error::ErrorKind};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Mode, Resolved};
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

/// The exit status of a reader that closed the pipe: 128 + SIGPIPE, as `common.broken_pipe_status`.
const BROKEN_PIPE: i32 = 141;
const AMBIGUOUS_LISTED: usize = 10;

fn command() -> Command {
    Command::new("show")
        .bin_name("mem show")
        .about("print chosen sections of notes")
        .infer_long_args(true)
        .disable_version_flag(true)
        .arg(
            Arg::new("paths")
                .value_name("PATH")
                .num_args(1..)
                .required(true),
        )
        .arg(
            Arg::new("section")
                .long("section")
                .value_name("SECTION")
                .action(ArgAction::Append)
                .help("a `## ` section to print (repeatable)"),
        )
        .arg(
            Arg::new("outline")
                .long("outline")
                .action(ArgAction::SetTrue)
                .help("list headings with line numbers"),
        )
        .arg(
            Arg::new("ranges")
                .long("ranges")
                .action(ArgAction::SetTrue)
                .help("with --outline: print start-end lines and word count per heading"),
        )
        .arg(
            Arg::new("all")
                .long("all")
                .action(ArgAction::SetTrue)
                .help("a synthesis: print the whole file, not its outline"),
        )
        .arg(
            Arg::new("project")
                .long("project")
                .value_name("NAME")
                .help("read a memory of this registered project"),
        )
        .arg(
            Arg::new("stored")
                .long("stored")
                .action(ArgAction::SetTrue)
                .help("a synthesis: print each reference as stored, not as `[n]`, the place of its note on the `Sources:` line"),
        )
}

/// `[--root ROOT | --root=ROOT] (show | read) REST...` split into the root and the rest; `None` for any other shape
/// (an abbreviation of `--root`, a root that looks like an option, another command).
fn split_args(args: &[OsString]) -> Option<(Option<&str>, &[OsString])> {
    let (root, rest) = match args {
        [flag, value, rest @ ..] if flag == "--root" => {
            let value = value.to_str().filter(|v| !v.starts_with('-'))?;
            (Some(value), rest)
        }
        [joined, rest @ ..] if joined.to_str()?.starts_with("--root=") => {
            (joined.to_str()?.strip_prefix("--root="), rest)
        }
        _ => (None, args),
    };
    let (word, rest) = rest.split_first()?;
    (word == "show" || word == "read").then_some((root, rest))
}

/// Whether `text` is a `YYYY-MM-DD` day that exists (year 1 to 9999), the only form `MEM_TODAY` is meant to take.
fn is_day(text: &str) -> bool {
    let number = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let parts: Vec<&str> = text.split('-').collect();
    let [year, month, day] = parts[..] else {
        return false;
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (number(year), number(month), number(day)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return false,
    };
    year >= 1 && (1..=last).contains(&day)
}

/// Whether the values of `id` sit next to each other on the command line.
fn contiguous(matches: &clap::ArgMatches, id: &str) -> bool {
    let indices: Vec<usize> = matches
        .indices_of(id)
        .map(Iterator::collect)
        .unwrap_or_default();
    indices.windows(2).all(|pair| pair[1] == pair[0] + 1)
}

/// Runs `mem show` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = split_args(args)?;
    let env = Env::from_process();
    // Show reads no date, so a clock pin changes nothing it prints; Python's `protocol.require` only rejects a
    // pin that is not a day, with its own message
    let clock_pinned = env.get("MEM_TEST_CLOCK") == Some("1")
        && env
            .get("MEM_TODAY")
            .is_some_and(|day| !day.is_empty() && !is_day(day));
    if env.get("MEM_SANDBOX") == Some("1")
        || env.get("MEM_REQUIRE_PROTOCOL").is_some()
        || clock_pinned
    {
        return None;
    }
    let words = std::iter::once(OsString::from("mem show")).chain(rest.iter().cloned());
    if rest.iter().any(|a| a.to_str().is_none()) {
        return None;
    }
    let matches = match command().try_get_matches_from(words) {
        Ok(matches) => matches,
        Err(error) if error.kind() == ErrorKind::DisplayHelp => {
            let _ = error.print();
            return Some(0);
        }
        // Any other parse error is argparse's to word and exit with: Python prints it
        Err(_) => return None,
    };
    // argparse takes `PATH...` as one run: a path after an option is an error there, and clap accepts it
    if !contiguous(&matches, "paths") || rest.iter().any(|a| a == "--") {
        return None;
    }
    let paths: Vec<&String> = matches.get_many("paths")?.collect();
    let sections: Vec<String> = matches
        .get_many::<String>("section")
        .map(|s| s.cloned().collect())
        .unwrap_or_default();
    let flag = |name: &str| matches.get_flag(name);
    if matches.get_one::<String>("project").is_some()
        || (flag("ranges") && !flag("outline"))
        || paths.iter().any(|p| {
            ["s:", "p:", "m:"]
                .iter()
                .any(|prefix| p.starts_with(prefix))
        })
    {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() {
        return None;
    }
    // A bare word that names no note may name a memory, which only Python looks up.
    let note_like = |p: &str| {
        p.contains('/')
            || p.as_bytes().ends_with(b".md") // exact, as `endswith`
            || !matches!(notes::resolve_note(&root, p, true), Resolved::None)
    };
    if !paths.iter().all(|p| note_like(p)) {
        return None;
    }
    if flag("outline") && !sections.is_empty() {
        eprintln!("mem: --outline and --section cannot be used together");
        return Some(2);
    }
    let mode = Mode {
        sections: sections.clone(),
        outline: flag("outline"),
        ranges: flag("ranges"),
    };
    Some(show(&root, &env, &paths, &sections, &mode))
}

fn show(root: &Path, env: &Env, paths: &[&String], sections: &[String], mode: &Mode) -> i32 {
    let mut blocks = Vec::new();
    let mut shown: Vec<String> = Vec::new();
    let mut ok = true;
    for arg in paths {
        match notes::resolve_note(root, arg, true) {
            Resolved::One(path, rel) => {
                let (block, readable) = notes::note_block(&path, &rel, mode);
                shown.push(rel);
                blocks.push(block);
                ok &= readable;
            }
            Resolved::Many(found) => {
                eprintln!("ambiguous: {arg} matches {} notes:", found.len());
                for rel in found.iter().take(AMBIGUOUS_LISTED) {
                    eprintln!("{rel}");
                }
                blocks.push(format!(
                    "== {arg}\n(ambiguous: {} notes match)",
                    found.len()
                ));
                ok = false;
            }
            Resolved::None => {
                eprintln!("mem: no note {arg}; find it with: mem search \"<words>\"");
                ok = false;
            }
        }
    }
    if !blocks.is_empty() {
        let mut out = std::io::stdout().lock();
        if writeln!(out, "{}", blocks.join("\n\n"))
            .and_then(|()| out.flush())
            .is_err()
        {
            return BROKEN_PIPE;
        }
    }
    if ok {
        let mut unique: Vec<String> = Vec::new();
        for rel in shown {
            if !unique.contains(&rel) {
                unique.push(rel);
            }
        }
        let strings = |items: &[String]| Json::List(items.iter().cloned().map(Json::Str).collect());
        if let Ok(cwd) = std::env::current_dir() {
            usage::log_usage(
                Some(root),
                &[
                    ("cmd", Json::Str("show".into())),
                    ("paths", strings(&unique)),
                    ("memories", Json::List(Vec::new())),
                    ("sections", strings(sections)),
                    ("outline", Json::Bool(mode.outline)),
                ],
                env,
                &usage::utc_now(),
                &cwd,
            );
        }
    }
    i32::from(!ok)
}

#[cfg(test)]
mod tests;
