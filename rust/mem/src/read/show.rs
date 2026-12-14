//! Mirrors `memory_cli/commands/read.py` (`cmd_show`).
//!
//! `mem show` (alias `read`) for notes, memory handles (`m:...`), syntheses (`s:...`) and project handles (`p:...`),
//! alone or mixed, native. The binary handles the call only when it can print exactly what the Python engine prints;
//! any other call goes to `mem-py` unchanged: `--ranges` without `--outline` (argparse words the usage error), a
//! memory handle, or a bare word that names no note, with `--project NAME` of a registered or linked project, a
//! protocol-pinned session. A bare word that names no note is shown as the memory it finds (`_is_memory_arg`), else
//! as a missing note.
//!
//! With no store folder (none set, or a path that is no folder) Python shows `m:`/`p:` handles and bare names that
//! find a memory (`mem._memories_need_no_store`) and refuses every other call with the no-store message, before
//! anything is shown: both are native. Handed over there: `--project NAME`, a sandboxed refusal, a synthesis handle.
//!
//! The command line is `mem [--root ROOT] show [options] PATH...`. `--help` comes from clap; a parse error is left to `mem-py`, so argparse words it.

use crate::cli::{self, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, Command};
use mem_core::config::{self, Env};
use mem_core::memories::{Deferral, ShowCall, memories_found, show_memories};
use mem_core::notes::{
    self, Answer, Flags, Mode, NamedProject, ProjectPartShown, Resolved, named_project,
    show_project_part, synthesis_block,
};
use mem_core::platform::sandbox;
use mem_core::platform::text_mode;
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::path::Path;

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
        // Python tests `args.project` by truthiness: an empty NAME is the same as no option
        project: matches
            .get_one::<String>("project")
            .filter(|name| !name.is_empty())
            .cloned(),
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
    let resolved = cli::resolve_store(root_arg, &env)?;
    let store = resolved.as_deref().filter(|folder| folder.is_dir());
    if store.is_none()
        && let Err(done) = gate_without_store(&request, resolved.as_deref(), &env)
    {
        return done;
    }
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
    if let Some(name) = project.as_deref()
        && let Some(code) = unknown_project(&env, name)?
    {
        return Ok(code);
    }
    let Some(root) = store else {
        return show_memories_only(&env, &paths, &sections, &mode);
    };
    let with_prefix = |prefix: &str| paths.iter().filter(|p| p.starts_with(prefix)).count();
    let whole = |prefix: &str| with_prefix(prefix) == paths.len();
    // a call of one kind is answered as a whole; handles of several kinds, or `p:`, are shown one by one
    if whole("m:") && project.is_none() {
        return show_handles(Some(root), &env, &paths, &sections, &mode);
    }
    if whole("s:") {
        return show_syntheses(root, &env, &paths, &mode, flags);
    }
    let bare = bare_memories(root, &env, project.as_deref(), &paths)?;
    if with_prefix("m:") + with_prefix("s:") + with_prefix("p:") == 0 && !bare.contains(&true) {
        return Ok(show_notes(root, &env, &paths, &sections, &mode));
    }
    let call = Mixed {
        root: Some(root),
        env: &env,
        project: project.as_deref(),
        sections: &sections,
        mode: &mode,
        flags,
    };
    show_mixed(&call, &paths, &bare)
}

/// `_memories_need_no_store` for a call with no store folder: `Ok` when every argument is an `m:` or `p:` handle or
/// a bare name that finds a memory (Python then shows them), else the refusal Python prints, before anything
/// is shown. `named` is the store path that is no folder, if one is set.
fn gate_without_store(request: &Request, named: Option<&Path>, env: &Env) -> Result<(), Handled> {
    if request.project.is_some() {
        return Err(cli::unported(
            "a memory looked up in a project without a store",
        ));
    }
    let handle = |path: &String| path.starts_with("m:") || path.starts_with("p:");
    let mut all_found = true;
    if !request.paths.iter().all(handle) {
        let cwd = cli::current_dir().map_err(Err)?;
        let today = config::today(env);
        let found = memories_found(&ShowCall {
            env,
            sandboxed: sandbox::active(env),
            cwd: &cwd,
            store: None,
            today: &today,
            args: &request.paths,
            sections: &request.sections,
        })
        .map_err(|why| Err(Deferral::unclassified(why)))?;
        all_found = request
            .paths
            .iter()
            .zip(found)
            .all(|(path, found)| handle(path) || found);
        // a memory name with `/` or ending `.md` passes Python's no-store gate, then `show` reads it as a note path
        // with no store and fails with a traceback
        // case-sensitive, as Python's `str.endswith`
        let note_like = |path: &String| path.contains('/') || path.as_bytes().ends_with(b".md");
        if all_found
            && request
                .paths
                .iter()
                .any(|path| !handle(path) && note_like(path))
        {
            return Err(cli::unported("a memory name Python reads as a note path"));
        }
    }
    if !all_found {
        return Err(match named {
            Some(folder) => cli::refuse_store_path(folder),
            None => cli::refuse_no_store(env),
        });
    }
    // the shown memories are the whole of it: a synthesis argument needs the store Python does not have here
    if request.paths.iter().any(|path| path.starts_with("s:")) {
        return Err(cli::unported("a synthesis handle that names a memory"));
    }
    Ok(())
}

/// Shows the memories of a call with no store folder, after [`gate_without_store`].
fn show_memories_only(env: &Env, paths: &[String], sections: &[String], mode: &Mode) -> Handled {
    if paths.iter().all(|p| p.starts_with("m:")) {
        return show_handles(None, env, paths, sections, mode);
    }
    let flags = Flags {
        all: false,
        stored: false,
    };
    let call = Mixed {
        root: None,
        env,
        project: None,
        sections,
        mode,
        flags,
    };
    show_mixed(&call, paths, &[])
}

/// `_other_projects` of `--project NAME`: `Some(2)` after saying the project is unknown, `None` when it is registered.
fn unknown_project(env: &Env, name: &str) -> Result<Option<i32>, Deferral> {
    match named_project(env, name) {
        NamedProject::Registered => Ok(None),
        NamedProject::Unknown => {
            text_mode::write_stderr(&format!(
                "mem: no project named {name} (see mem projects list)\n"
            ));
            Ok(Some(2))
        }
        NamedProject::UnreadableRegistry => {
            cli::byte_exact("a registry that cannot be read: Python words the error")
        }
        NamedProject::Defer(why) => cli::unported(why),
    }
}

/// Shows notes only (every path is a note: found, shaped like one, or a bare word that names no memory either).
fn show_notes(root: &Path, env: &Env, paths: &[String], sections: &[String], mode: &Mode) -> i32 {
    match show(root, paths, mode) {
        Ok(shown) => {
            log_usage(Some(root), env, (&shown, &[]), sections, mode);
            0
        }
        Err(code) => code,
    }
}

/// A path that can only be a note, or that names one; any other bare word may name a memory (`_is_memory_arg`).
fn note_like(root: &Path, path: &str) -> bool {
    note_shaped(path) || !matches!(notes::resolve_note(root, path, true), Resolved::None)
}

/// Whether each argument is a bare word that names a memory and no note, as `_is_memory_arg` tells for the words
/// `m:`, `s:` and `p:` do not start; the memories are looked up only when such a word is there.
fn bare_memories(
    root: &Path,
    env: &Env,
    project: Option<&str>,
    paths: &[String],
) -> Result<Vec<bool>, Deferral> {
    let handle = |path: &String| ["m:", "s:", "p:"].iter().any(|p| path.starts_with(p));
    let words: Vec<String> = paths
        .iter()
        .filter(|path| !handle(path) && !note_like(root, path))
        .cloned()
        .collect();
    if words.is_empty() {
        return Ok(vec![false; paths.len()]);
    }
    if project.is_some() {
        return cli::unported("a memory name looked up in a registered project (--project NAME)");
    }
    let cwd = cli::current_dir()?;
    let today = config::today(env);
    let found = memories_found(&ShowCall {
        env,
        sandboxed: sandbox::active(env),
        cwd: &cwd,
        store: Some(root),
        today: &today,
        args: &words,
        sections: &[],
    })
    .map_err(Deferral::unclassified)?;
    let mut found = found.into_iter();
    Ok(paths
        .iter()
        .map(|path| words.contains(path) && found.next().unwrap_or(false))
        .collect())
}

/// A call with handles of several kinds (or `p:`), shown one argument at a time as Python's `_show_mixed` does.
struct Mixed<'a> {
    /// `None` without a store: only memories are shown then.
    root: Option<&'a Path>,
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
    let Some(root) = call.root else {
        return cli::unported("a synthesis handle without a store");
    };
    Ok(match synthesis_block(root, arg, call.mode, call.flags) {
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
    })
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
            let stderr = notes::ambiguous_text(arg, &found);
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

/// `bare` tells which arguments are memory names without `m:` (see [`bare_memories`]; empty without a store).
fn show_mixed(call: &Mixed, paths: &[String], bare: &[bool]) -> Handled {
    let cwd = cli::current_dir()?;
    let mut all = Part::default();
    let mut stopped = false;
    // every decision to hand the call over comes before the first print
    for (at, arg) in paths.iter().enumerate() {
        let part = if arg.starts_with("p:") {
            let Some(part) = project_part(call, arg, &cwd)? else {
                all.stderr.push_str("mem: not inside a project\n");
                stopped = true;
                break;
            };
            part
        } else if arg.starts_with("s:") {
            synthesis_part(call, arg)?
        } else if let Some(root) = call.root.filter(|_| !arg.starts_with("m:") && !bare[at]) {
            note_part(root, arg, call.mode)
        } else {
            // without a store every argument is a handle or a bare name that found a memory (`gate_without_store`)
            memory_part(call, arg, &cwd)?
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
    root: Option<&Path>,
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
        log_usage(Some(root), env, (&[], &[]), &mode.sections, mode);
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
    root: Option<&Path>,
    env: &Env,
    (shown, memories): (&[String], &[String]),
    sections: &[String],
    mode: &Mode,
) {
    let strings = |items: &[String]| Json::List(items.iter().cloned().map(Json::Str).collect());
    let cwd = std::env::current_dir().ok();
    usage::log_usage(
        root,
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
