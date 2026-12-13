//! Mirrors `memory_cli/commands/read.py` (`cmd_show`).
//!
//! `mem show` (alias `read`) for notes, memory handles (`m:...`), syntheses (`s:...`) and project handles (`p:...`),
//! alone or mixed, native. The binary handles the call only when it can print exactly what the Python engine prints;
//! any other call (a store that does not exist, `--ranges` without `--outline`, whose usage error argparse words, a
//! memory handle with `--project NAME` of a registered or linked project, a protocol-pinned session)
//! goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] show [options] PATH...`. `--help` comes from clap; a parse error is left to `mem-py`, so argparse words it.

use crate::cli::{self, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, Command};
use mem_core::config::{self, Env};
use mem_core::memories::locations::Locations;
use mem_core::memories::{Deferral, ShowCall, show_memories};
use mem_core::notes::{
    self, Answer, Flags, Mode, ProjectPartShown, Resolved, show_project_part, synthesis_block,
};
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
    /// `--project NAME`.
    project: Option<String>,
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
        project: matches.get_one::<String>("project").cloned(),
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
    // Python's refusal table runs once the line is parsed, before the store is looked at
    let project_option: Vec<(&str, &str)> = request
        .project
        .as_deref()
        .map(|name| ("project", name))
        .into_iter()
        .collect();
    if let Err(done) = cli::sandbox_gate(&env, "show", &project_option) {
        return done;
    }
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
        project,
        mode,
        flags,
    } = request;
    if mode.ranges && !mode.outline {
        // argparse prints its usage with the error, and wraps it to the terminal
        return cli::byte_exact("a usage error: --ranges needs --outline");
    }
    if mode.outline && !sections.is_empty() {
        text_mode::write_stderr("mem: --outline and --section cannot be used together\n");
        return Ok(2);
    }
    if let Some(code) = project
        .as_deref()
        .map(|name| unknown_project(&env, name))
        .transpose()?
        .flatten()
    {
        return Ok(code);
    }
    let with_prefix = |prefix: &str| paths.iter().filter(|p| p.starts_with(prefix)).count();
    let whole = |prefix: &str| with_prefix(prefix) == paths.len();
    // a call of one kind is answered as a whole; handles of several kinds, or `p:`, are shown one by one
    if whole("m:") && project.is_none() {
        return show_handles(&root, &env, &paths, &sections, &mode);
    }
    if whole("s:") {
        return show_syntheses(&root, &env, &paths, &mode, flags);
    }
    if with_prefix("m:") + with_prefix("s:") + with_prefix("p:") == 0 {
        return show_notes(&root, &env, &paths, &sections, &mode);
    }
    let call = Mixed {
        root: &root,
        env: &env,
        project: project.as_deref(),
        sections: &sections,
        mode: &mode,
        flags,
    };
    show_mixed(&call, &paths)
}

/// `_other_projects` of `--project NAME`: `Some(2)` after saying the project is unknown, `None` when it is registered.
fn unknown_project(env: &Env, name: &str) -> Result<Option<i32>, Deferral> {
    let folders = Locations::new(env, sandbox::active(env))
        .or_else(|_| cli::unported("a ~user store path Python expands"))?;
    let registry = folders
        .registry()
        .or_else(|_| cli::byte_exact("a registry that cannot be read: Python words the error"))?;
    if registry.iter().any(|entry| entry.name == name) {
        return Ok(None);
    }
    // a project reached by a link's slug or alias (`_stored_link`) is not read here
    let linked = folders
        .has_live_links()
        .or_else(|_| cli::unported("a store whose links cannot be read"))?;
    if linked {
        return cli::unported("a project named by a store link (slug or alias lookup)");
    }
    text_mode::write_stderr(&format!(
        "mem: no project named {name} (see mem projects list)\n"
    ));
    Ok(Some(2))
}

/// Shows notes only (every path is a note, found or shaped like one).
fn show_notes(
    root: &Path,
    env: &Env,
    paths: &[String],
    sections: &[String],
    mode: &Mode,
) -> Handled {
    if !paths.iter().all(|p| note_like(root, p)) {
        return cli::unported("a path that is no note or handle");
    }
    match show(root, paths, mode) {
        Ok(shown) => {
            log_usage(root, env, (&shown, &[]), sections, mode);
            Ok(0)
        }
        Err(code) => Ok(code),
    }
}

/// A path that can only be a note, or that names one; any other bare word may name a memory, which only Python
/// decides.
fn note_like(root: &Path, path: &str) -> bool {
    note_shaped(path) || !matches!(notes::resolve_note(root, path, true), Resolved::None)
}

/// A call with handles of several kinds (or `p:`), shown one argument at a time as Python's `_show_mixed` does.
struct Mixed<'a> {
    root: &'a Path,
    env: &'a Env,
    project: Option<&'a str>,
    sections: &'a [String],
    mode: &'a Mode,
    flags: Flags,
}

/// What showing one argument produced (`_ShowPart`), with what it said on stderr.
#[derive(Default)]
struct Part {
    blocks: Vec<String>,
    stderr: String,
    shown: Vec<String>,
    memories: Vec<String>,
    failed: bool,
    refused: bool,
}

fn not_found(arg: &str) -> String {
    format!("== {arg}\n(not found)")
}

/// `_show_project_handle`; `None` when the session is in no project and the call stops.
fn project_part(call: &Mixed, arg: &str, cwd: &Path) -> Result<Option<Part>, Deferral> {
    if call.project.is_some() || !call.sections.is_empty() {
        return Ok(Some(Part {
            blocks: vec![not_found(arg)],
            stderr: format!("mem: --project and --section do not apply to `p:` handles ({arg})\n"),
            failed: true,
            refused: true,
            ..Part::default()
        }));
    }
    Ok(match show_project_part(call.env, cwd, arg) {
        ProjectPartShown::Block(block) => Some(Part {
            blocks: vec![block],
            ..Part::default()
        }),
        ProjectPartShown::Failed { message, refused } => Some(Part {
            blocks: vec![not_found(arg)],
            stderr: format!("mem: {message}\n"),
            failed: true,
            refused,
            ..Part::default()
        }),
        ProjectPartShown::NoProject => None,
        ProjectPartShown::Defer(why) => return cli::unported(why),
    })
}

/// `_synthesis_block` of one `s:` argument.
fn synthesis_part(call: &Mixed, arg: &str) -> Result<Part, Deferral> {
    Ok(
        match synthesis_block(call.root, arg, call.mode, call.flags) {
            Answer::Block(block) => Part {
                blocks: vec![block],
                ..Part::default()
            },
            Answer::Missing { message, block } => Part {
                blocks: vec![block],
                stderr: format!("mem: {message}\n"),
                failed: true,
                ..Part::default()
            },
            Answer::Defer => return cli::unported("a shown memory this port cannot answer"),
        },
    )
}

/// `_show_memory_handle` of one `m:` argument.
fn memory_part(call: &Mixed, arg: &str, cwd: &Path) -> Result<Part, Deferral> {
    if call.project.is_some() {
        return cli::unported("a memory handle read from a registered project (--project NAME)");
    }
    let today = config::today(call.env);
    let args = [arg.to_owned()];
    let shown = show_memories(&ShowCall {
        env: call.env,
        sandboxed: sandbox::active(call.env),
        cwd,
        store: call.root,
        today: &today,
        args: &args,
        sections: call.sections,
    })
    .map_err(Deferral::unclassified)?;
    let block = shown.stdout.strip_suffix('\n').unwrap_or(&shown.stdout);
    Ok(Part {
        blocks: if block.is_empty() {
            Vec::new()
        } else {
            vec![block.to_owned()]
        },
        stderr: shown.stderr,
        memories: shown.opened,
        failed: shown.code != 0,
        ..Part::default()
    })
}

/// The note a bare path names, as `show` of that one path.
fn note_part(root: &Path, arg: &str, mode: &Mode) -> Part {
    match notes::resolve_note(root, arg, true) {
        Resolved::One(path, rel) => {
            let (block, readable) = notes::note_block(&path, &rel, mode);
            Part {
                blocks: vec![block],
                shown: vec![rel],
                failed: !readable,
                ..Part::default()
            }
        }
        Resolved::Many(found) => {
            let listed: String = found
                .iter()
                .take(AMBIGUOUS_LISTED)
                .flat_map(|rel| [rel.as_str(), "\n"])
                .collect();
            let stderr = format!("ambiguous: {arg} matches {} notes:\n{listed}", found.len());
            Part {
                blocks: vec![format!(
                    "== {arg}\n(ambiguous: {} notes match)",
                    found.len()
                )],
                stderr,
                failed: true,
                ..Part::default()
            }
        }
        Resolved::None => Part {
            stderr: format!("mem: no note {arg}; find it with: mem search \"<words>\"\n"),
            failed: true,
            ..Part::default()
        },
    }
}

fn show_mixed(call: &Mixed, paths: &[String]) -> Handled {
    let cwd = cli::current_dir()?;
    let mut all = Part::default();
    let mut stopped = false;
    // every decision to hand the call over comes before the first print
    for arg in paths {
        let part = if arg.starts_with("p:") {
            let Some(part) = project_part(call, arg, &cwd)? else {
                all.stderr.push_str("mem: not inside a project\n");
                stopped = true;
                break;
            };
            part
        } else if arg.starts_with("s:") {
            synthesis_part(call, arg)?
        } else if arg.starts_with("m:") {
            memory_part(call, arg, &cwd)?
        } else if note_like(call.root, arg) {
            note_part(call.root, arg, call.mode)
        } else {
            return cli::unported("a path that is no note or handle");
        };
        all.blocks.extend(part.blocks);
        all.stderr.push_str(&part.stderr);
        all.shown.extend(part.shown);
        all.memories.extend(part.memories);
        all.failed |= part.failed;
        all.refused |= part.refused;
    }
    let blocks = if stopped || all.blocks.is_empty() {
        String::new()
    } else {
        format!("{}\n", all.blocks.join("\n\n"))
    };
    if let Err(code) = cli::emit(blocks.as_bytes(), all.stderr.as_bytes()) {
        return Ok(code);
    }
    if stopped {
        return Ok(2);
    }
    if !all.failed {
        log_usage(
            call.root,
            call.env,
            (&unique(all.shown), &unique(all.memories)),
            call.sections,
            call.mode,
        );
    }
    Ok(if all.refused {
        2
    } else {
        i32::from(all.failed)
    })
}

/// The items once each, in order.
fn unique(items: Vec<String>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for item in items {
        if !found.contains(&item) {
            found.push(item);
        }
    }
    found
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
    let mut all = Part::default();
    for arg in paths {
        let part = note_part(root, arg, mode);
        text_mode::write_stderr(&part.stderr);
        all.blocks.extend(part.blocks);
        all.shown.extend(part.shown);
        all.failed |= part.failed;
    }
    if !all.blocks.is_empty() {
        cli::emit(format!("{}\n", all.blocks.join("\n\n")).as_bytes(), b"")?;
    }
    if all.failed {
        return Err(1);
    }
    Ok(unique(all.shown))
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
