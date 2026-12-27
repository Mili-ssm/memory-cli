//! Mirrors `memory_cli/commands/read.py` (`cmd_stats`).
//!
//! `mem stats`, native. As `index.rs`: the binary prints only what the Python engine prints, and any other call
//! returns `None` and goes to `mem-py` unchanged: a parse error or an abbreviation, `PATH` without `--orphans`
//! (argparse prints the top-level usage), a protocol-pinned session, an environment or a path that is
//! not text, a store that is not a folder, a path of the store Python words itself, and any store this port does not
//! read as Python does (`mem_core::notes::summarize`).
//!
//! The command line is `mem [--root ROOT] stats [--orphans] [PATH...]`; `PATH` words stand before or after
//! `--orphans`, never on both sides (argparse refuses the second group). `--help` goes to Python, which words it as argparse does.

use crate::cli::{self, Parsed};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, Command};
use mem::installation;
use mem_core::config::{self, Env};
use mem_core::memories::{Outcome, StatsCall, memory_line};
use mem_core::notes::{self, KINDS, Stop, Summary};
use mem_core::platform::sandbox;
use mem_core::py;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

fn command() -> Command {
    Command::new("stats")
        .bin_name("mem stats")
        .about("print note, topic and size counts")
        .disable_version_flag(true)
        .arg(
            Arg::new("orphans")
                .long("orphans")
                .action(ArgAction::SetTrue)
                .help("list notes no other file links to"),
        )
        .arg(
            Arg::new("paths")
                .value_name("PATH")
                .num_args(0..)
                .help("with --orphans: only these notes or folders"),
        )
}

/// What `mem stats` was asked.
struct Request {
    orphans: bool,
    paths: Vec<String>,
}

/// Whether `--orphans` has `PATH` words on both sides: argparse takes the first group and refuses the second.
fn paths_on_both_sides(words: &[&str]) -> bool {
    words
        .iter()
        .position(|word| *word == "--orphans")
        .is_some_and(|at| at > 0 && at + 1 < words.len())
}

/// What `mem stats WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Request> {
    let words = cli::plain_words(rest)?;
    let matches = match cli::parse(command(), &words) {
        // argparse words its own help
        Parsed::Help(_) | Parsed::Defer => return None,
        Parsed::Matches(matches) => matches,
    };
    let orphans = matches.get_flag("orphans");
    let paths: Vec<String> = matches
        .get_many::<String>("paths")
        .map(|paths| paths.cloned().collect())
        .unwrap_or_default();
    // `PATH needs --orphans` is a usage error that argparse prints with the usage of `mem`
    if (!orphans && !paths.is_empty()) || paths_on_both_sides(&words) {
        return None;
    }
    Some(Request { orphans, paths })
}

/// `str(Path(root))` when it is the text the root was given in: no empty or `.` component, no trailing separator.
/// `None` for any other spelling, which pathlib would write differently.
fn shown(root: &Path) -> Option<&str> {
    let text = root.to_str().filter(|text| !text.contains('\0'))?;
    let normal: PathBuf = root.components().collect();
    let plain = normal.as_os_str() == root.as_os_str()
        && !root.components().any(|part| part == Component::CurDir)
        && !(cfg!(windows) && text.contains('/'));
    plain.then_some(text)
}

/// `store: ROOT (from SOURCE)` names where the store came from, as `common.store_source` words it.
fn source_name(root_arg: Option<&str>, env: &Env) -> Option<&'static str> {
    Some(
        match config::store_source_for(cfg!(windows), root_arg, env)? {
            config::StoreSource::Root => "--root",
            config::StoreSource::MemStore => "MEM_STORE",
            config::StoreSource::ConfigFile => "config file",
            config::StoreSource::Default => "default",
        },
    )
}

/// Everything the default mode prints, read.
struct Report<'a> {
    store: &'a str,
    source: &'a str,
    memory_line: Option<String>,
    summary: Summary,
    script_lines: usize,
    usage_entries: usize,
}

/// The text of the default mode, in Python's order of lines.
fn render(report: &Report<'_>) -> String {
    let summary = &report.summary;
    let mut lines = vec![format!("store: {} (from {})", report.store, report.source)];
    lines.extend(report.memory_line.clone());
    lines.extend(
        KINDS
            .iter()
            .zip(summary.kinds)
            .map(|(kind, count)| format!("{kind}: {count}")),
    );
    if let Some((syntheses, parts)) = summary.syntheses {
        lines.push(format!("syntheses: {syntheses} ({parts} parts)"));
    }
    lines.extend(
        summary
            .domains
            .iter()
            .map(|d| format!("{}/{}: {}", d.kind, d.name, d.notes)),
    );
    lines.push(format!("orphans: {}", summary.orphans));
    lines.push(format!("topics: {}", summary.topics));
    lines.push(format!("characters: {}", summary.chars));
    lines.push(format!("tokens: {}", summary.chars / 4));
    lines.push(format!("mem.py lines: {}", report.script_lines));
    lines.push(format!("usage log entries: {}", report.usage_entries));
    lines.join("\n") + "\n"
}

/// `_stats_usage_entries`: the newlines of the usage log, none when it cannot be read.
fn usage_entries(env: &Env) -> usize {
    config::data_dir(env)
        .and_then(|data| std::fs::read(data.join("usage").join("log.jsonl")).ok())
        .map_or(0, |bytes| bytes.split(|b| *b == b'\n').count() - 1)
}

/// `memory_cli/mem.py` as it was when the binary was built (the wheel is built from the same tree), for a binary with
/// no Python installation beside it.
const SCRIPT: &str = include_str!("../../../../memory_cli/mem.py");

/// The lines of `memory_cli/mem.py`: the installed file Python counts when a launcher sits beside the binary (`None`
/// when that installation or file is not exact), else the copy built in.
fn script_lines(env: &Env) -> Option<usize> {
    if crate::fallback::launcher().is_none() {
        return Some(py::line_count(SCRIPT));
    }
    let script = installation::install(env)?
        .package_parent()
        .join("memory_cli/mem.py");
    let text = String::from_utf8(std::fs::read(script).ok()?).ok()?;
    Some(py::line_count(&text))
}

/// `mem stats --orphans`: the orphan notes inside `paths`, one per line.
fn orphans(root: &Path, paths: &[String]) -> Handled {
    match notes::orphans_in(root, paths) {
        Ok(found) => {
            let out = found.iter().fold(String::new(), |mut out, rel| {
                out.push_str(rel);
                out.push('\n');
                out
            });
            Ok(cli::finish(out.as_bytes(), b"", 0))
        }
        Err(Stop::Message(message)) => {
            eprintln!("mem: {message}");
            Ok(2)
        }
        Err(Stop::Unsupported) => cli::unported("a store content the loaders do not support"),
    }
}

/// The default mode, or `None` for a store Python must count.
fn counts(root: &Path, root_arg: Option<&str>, env: &Env) -> Handled {
    let (store, source) = (
        shown(root).or_unported("a store this port cannot name")?,
        source_name(root_arg, env).or_unported("a store this port cannot name")?,
    );
    let cwd = cli::current_dir()?;
    let today = config::today(env);
    let call = StatsCall {
        env,
        sandboxed: sandbox::active(env),
        cwd: &cwd,
        store: Some(root),
        today: &today,
    };
    let report = Report {
        store,
        source,
        memory_line: match memory_line(&call) {
            Ok(line) => line,
            Err(Outcome::Defer(why)) => return Err(why),
            Err(Outcome::Done { .. }) => {
                return cli::unported("a memory line this port cannot build");
            }
        },
        summary: notes::summarize(root)
            .ok()
            .or_unported("a store content the loaders do not support")?,
        script_lines: script_lines(env).or_unported("script lines this port cannot read")?,
        usage_entries: usage_entries(env),
    };
    Ok(cli::finish(render(&report).as_bytes(), b"", 0))
}

/// Runs `mem stats` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["stats"]).or_not_mine()?;
    let env = Env::from_process();
    // canonical words: a plain one is a PATH, which `plan` takes only beside `--orphans`
    if !rest.iter().any(|word| word == "--orphans")
        && rest
            .iter()
            .any(|word| !cli::is_option(&word.to_string_lossy()))
    {
        return Ok(cli::usage_refusal("PATH needs --orphans"));
    }
    let request = plan(rest).or_unparsed(&["stats"], rest)?;
    if let Some(code) = cli::refuse_unreadable(&env, &[]) {
        return Ok(code);
    }
    // Python words the paths of a Windows hub its own way
    if request.orphans && cfg!(windows) {
        return cli::unported("a Windows hub path Python words its own way");
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if request.orphans {
        orphans(&root, &request.paths)
    } else {
        counts(&root, root_arg, &env)
    }
}

#[cfg(test)]
mod tests;
