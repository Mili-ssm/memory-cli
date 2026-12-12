//! Mirrors `memory_cli/commands/read.py` (`cmd_show`).
//!
//! `mem show` (alias `read`) for notes, or for memory handles (`m:...`) alone, native. The binary handles the call
//! only when it can print exactly what the Python engine prints; any other call (a synthesis or a project handle,
//! notes mixed with handles, a store that does not exist, `--project`, a protocol-pinned session)
//! returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] show [options] PATH...`. `--help` comes from clap; a parse error is left to `mem-py`, so argparse words it.

use crate::cli::{self, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, Command};
use mem_core::config::{self, Env};
use mem_core::memories::{Deferral, ShowCall, show_memories};
use mem_core::notes::{self, Answer, Flags, Mode, Resolved, synthesis_block};
use mem_core::platform::sandbox;
use mem_core::platform::text_mode;
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::path::Path;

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

fn split_args(args: &[OsString]) -> Option<(Option<&str>, &[OsString])> {
    cli::split_args(args, &["show", "read"])
}

/// Whether the values of `id` sit next to each other on the command line.
fn contiguous(matches: &clap::ArgMatches, id: &str) -> bool {
    let indices: Vec<usize> = matches
        .indices_of(id)
        .map(Iterator::collect)
        .unwrap_or_default();
    indices.windows(2).all(|pair| pair[1] == pair[0] + 1)
}

/// A call `mem show` prints by itself, before the store is looked at.
struct Request {
    paths: Vec<String>,
    sections: Vec<String>,
    mode: Mode,
    flags: Flags,
}

/// A path argument that can only be a note: a bare word that is neither may name a memory, which only Python looks up.
fn note_shaped(path: &str) -> bool {
    path.contains('/') || path.as_bytes().ends_with(b".md") // exact, as `endswith`
}

/// What `mem show WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Step<Request>> {
    let matches = match cli::parse(command(), &cli::plain_words(rest)?) {
        Parsed::Help(error) => return Some(Step::Help(error)),
        Parsed::Matches(matches) => matches,
        Parsed::Defer => return None,
    };
    // argparse takes `PATH...` as one run: a path after an option is an error there, and clap accepts it
    if !contiguous(&matches, "paths") {
        return None;
    }
    let paths: Vec<String> = matches.get_many::<String>("paths")?.cloned().collect();
    let sections: Vec<String> = matches
        .get_many::<String>("section")
        .map(|s| s.cloned().collect())
        .unwrap_or_default();
    let flag = |name: &str| matches.get_flag(name);
    if matches.get_one::<String>("project").is_some()
        || (flag("ranges") && !flag("outline"))
        || paths.iter().any(|p| p.starts_with("p:"))
    {
        return None;
    }
    let mode = Mode {
        sections: sections.clone(),
        outline: flag("outline"),
        ranges: flag("ranges"),
    };
    let flags = Flags {
        all: flag("all"),
        stored: flag("stored"),
    };
    Some(Step::Run(Request {
        paths,
        sections,
        mode,
        flags,
    }))
}

/// Runs `mem show` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = split_args(args).or_not_mine()?;
    let env = Env::from_process();
    let request = match plan(rest).or_unparsed(&["show"], rest)? {
        Step::Help(error) => return Ok(cli::print_help(&error)),
        Step::Run(request) => request,
    };
    // without a store Python still shows `m:`/`p:` handles and bare names that find a memory
    // (`mem._memories_need_no_store`, `common._find_memory`): only it can tell those from a refusal
    if matches!(config::resolve_store(root_arg, &env), Ok(None)) {
        return cli::unported("a handle or bare name Python resolves without a store");
    }
    let root = match cli::store_folder(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    let Request {
        paths,
        sections,
        mode,
        flags,
    } = request;
    if mode.outline && !sections.is_empty() {
        text_mode::write_stderr("mem: --outline and --section cannot be used together\n");
        return Ok(2);
    }
    let with_prefix = |prefix: &str| paths.iter().filter(|p| p.starts_with(prefix)).count();
    // notes and handles of several kinds in one call are shown one by one by Python
    if with_prefix("m:") > 0 {
        return if with_prefix("m:") == paths.len() {
            show_handles(&root, &env, &paths, &sections, &mode)
        } else {
            cli::unported("handles of several kinds in one call")
        };
    }
    if with_prefix("s:") > 0 {
        return if with_prefix("s:") == paths.len() {
            show_syntheses(&root, &env, &paths, &mode, flags)
        } else {
            cli::unported("handles of several kinds in one call")
        };
    }
    let note_like = |p: &String| {
        note_shaped(p) || !matches!(notes::resolve_note(&root, p, true), Resolved::None)
    };
    if !paths.iter().all(note_like) {
        return cli::unported("a path that is no note or handle");
    }
    match show(&root, &paths, &mode) {
        Ok(shown) => {
            log_usage(&root, &env, (&shown, &[]), &sections, &mode);
            Ok(0)
        }
        Err(code) => Ok(code),
    }
}

/// Prints the memories the `m:` handles name; `None` when Python must answer.
fn show_handles(
    root: &Path,
    env: &Env,
    handles: &[String],
    sections: &[String],
    mode: &Mode,
) -> Handled {
    let cwd = cli::current_dir()?;
    let today = config::today(env);
    let call = ShowCall {
        env,
        sandboxed: sandbox::active(env),
        cwd: &cwd,
        store: root,
        today: &today,
        args: handles,
        sections,
    };
    let shown = show_memories(&call).map_err(Deferral::unclassified)?;
    if let Err(code) = cli::emit(shown.stdout.as_bytes(), shown.stderr.as_bytes()) {
        return Ok(code);
    }
    if shown.code == 0 {
        let mut opened: Vec<String> = Vec::new();
        for handle in shown.opened {
            if !opened.contains(&handle) {
                opened.push(handle);
            }
        }
        log_usage(root, env, (&[], &opened), sections, mode);
    }
    Ok(shown.code)
}

/// Prints the syntheses the `s:` arguments name; `None` when Python must answer.
fn show_syntheses(
    root: &Path,
    env: &Env,
    references: &[String],
    mode: &Mode,
    flags: Flags,
) -> Handled {
    let (mut blocks, mut messages) = (Vec::new(), Vec::<String>::new());
    for reference in references {
        match synthesis_block(root, reference, mode, flags) {
            Answer::Block(block) => blocks.push(block),
            Answer::Missing { message, block } => {
                messages.push(format!("mem: {message}\n"));
                blocks.push(block);
            }
            Answer::Defer => return cli::unported("a shown memory this port cannot answer"),
        }
    }
    let found = messages.is_empty();
    let stdout = format!("{}\n", blocks.join("\n\n"));
    if let Err(code) = cli::emit(stdout.as_bytes(), messages.concat().as_bytes()) {
        return Ok(code);
    }
    if found {
        log_usage(root, env, (&[], &[]), &mode.sections, mode);
    }
    Ok(i32::from(!found))
}

/// Prints the notes asked for; the notes shown, once each, when every one was found and readable, else the exit
/// status (1, or 141 when the reader closed the pipe).
fn show(root: &Path, paths: &[String], mode: &Mode) -> Result<Vec<String>, i32> {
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
                text_mode::write_stderr(&format!(
                    "ambiguous: {arg} matches {} notes:\n",
                    found.len()
                ));
                for rel in found.iter().take(AMBIGUOUS_LISTED) {
                    text_mode::write_stderr(&format!("{rel}\n"));
                }
                blocks.push(format!(
                    "== {arg}\n(ambiguous: {} notes match)",
                    found.len()
                ));
                ok = false;
            }
            Resolved::None => {
                text_mode::write_stderr(&format!(
                    "mem: no note {arg}; find it with: mem search \"<words>\"\n"
                ));
                ok = false;
            }
        }
    }
    if !blocks.is_empty() {
        cli::emit(format!("{}\n", blocks.join("\n\n")).as_bytes(), b"")?;
    }
    if !ok {
        return Err(1);
    }
    let mut unique: Vec<String> = Vec::new();
    for rel in shown {
        if !unique.contains(&rel) {
            unique.push(rel);
        }
    }
    Ok(unique)
}

/// The usage line: the notes shown and the memory handles shown (`paths`, `memories`).
fn log_usage(
    root: &Path,
    env: &Env,
    (shown, memories): (&[String], &[String]),
    sections: &[String],
    mode: &Mode,
) {
    let strings = |items: &[String]| Json::List(items.iter().cloned().map(Json::Str).collect());
    let cwd = std::env::current_dir().ok();
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("show".into())),
            ("paths", strings(shown)),
            ("memories", strings(memories)),
            ("sections", strings(sections)),
            ("outline", Json::Bool(mode.outline)),
        ],
        env,
        &usage::utc_stamp(env),
        cwd.as_deref(),
    );
}

#[cfg(test)]
mod tests;
