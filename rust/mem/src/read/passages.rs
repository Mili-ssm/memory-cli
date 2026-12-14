//! Mirrors `memory_cli/commands/read.py` (`cmd_passages`).
//!
//! `mem passages PATH QUERY`, native: the windows of a literature note's local source text that best match the query,
//! in the words of the Python engine. As `related.rs`, the binary prints only what Python prints and hands any other
//! call over unchanged: an argument clap and argparse read differently, a `--count` or `--words` argparse's `int()`
//! reads differently (or past the machine's range), a note name whose stem `pathlib` words differently, a store
//! whose files Python would fail on (`mem: cannot read passages: ...` carries the operating system's text), and the
//! usage error of a query with no words while the terminal could change how argparse prints it (`COLUMNS`, colour
//! variables, a terminal on stdout or stderr).
//!
//! Every line is gathered before any is written, so a call that turns out to need Python has printed nothing; the
//! usage line follows a call that printed.

use crate::cli::{self, Handled, OrDefer, Parsed};
use clap::{Arg, Command};
use mem_core::config::Env;
use mem_core::memories::{Deferral, tokenize};
use mem_core::notes::{self, Resolved};
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

const DEFAULT_COUNT: usize = 5;
const DEFAULT_WORDS: usize = 500;
/// Notes an ambiguity refusal lists.
const AMBIGUOUS_LISTED: usize = 10;
/// `parser.error`'s usage of the top-level parser, as argparse prints it where no terminal sets the width.
const USAGE: &str = "usage: mem [-h] [--root ROOT]\n           {check,index,find,search,passages,related,show,read,topics,stats,review,fetch-sources,search-eval,rename,note,import,import-recover,unify,new,remember,session-index,compact-log,signal,confirm,observe,refute,forget,move,triage,supersede,merge,distinct,restore,promote,memories,curate,rules,settle,project-synthesis,synthesis,terms,projects,init,lifetimes,history,memory,install-command,protocol,diagnostics} ...\n";
/// Variables that change how argparse prints an error.
const PRINT_VARIABLES: [&str; 3] = ["COLUMNS", "PYTHON_COLORS", "FORCE_COLOR"];

fn command() -> Command {
    Command::new("passages")
        .bin_name("mem passages")
        .about("print the passages of a note's local source that best match")
        .infer_long_args(true)
        .disable_version_flag(true)
        .arg(Arg::new("path").value_name("PATH").required(true))
        .arg(Arg::new("query").required(true))
        .arg(
            Arg::new("count")
                .long("count")
                .value_name("COUNT")
                .help("passages to print (default: 5)"),
        )
        .arg(
            Arg::new("words")
                .long("words")
                .value_name("WORDS")
                .help("words per passage (default: 500)"),
        )
}

/// A call `mem passages` prints by itself.
struct Request {
    path: String,
    query: String,
    count: usize,
    words: usize,
}

/// A number of the usage log, which holds a signed 64-bit integer.
fn number(text: Option<&String>, default: usize) -> Option<usize> {
    super::args::count(text, default).filter(|n| *n >= 1 && i64::try_from(*n).is_ok())
}

/// What `mem passages WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Request> {
    let Parsed::Matches(matches) = cli::parse(command(), &cli::plain_words(rest)?) else {
        // clap words the help and its errors differently from argparse: Python prints them
        return None;
    };
    Some(Request {
        path: matches.get_one::<String>("path")?.clone(),
        query: matches.get_one::<String>("query")?.clone(),
        count: number(matches.get_one("count"), DEFAULT_COUNT)?,
        words: number(matches.get_one("words"), DEFAULT_WORDS)?,
    })
}

/// What the command prints, stdout and stderr, and its exit status; `logged` is the note the usage log names and the
/// number of passages shown, for a call that got as far as reading the source.
struct Printed {
    out: String,
    err: String,
    code: i32,
    logged: Option<(String, usize)>,
}

impl Printed {
    fn refuse(code: i32, err: String) -> Self {
        Self {
            out: String::new(),
            err,
            code,
            logged: None,
        }
    }
}

/// Runs `mem passages` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["passages"]).or_not_mine()?;
    let env = Env::from_process();
    let request = plan(rest).or_unparsed(&["passages"], rest)?;
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    let printed = answer(&root, &request, &env)?;
    let code = cli::finish(printed.out.as_bytes(), printed.err.as_bytes(), printed.code);
    if let Some((rel, hits)) = &printed.logged {
        log_usage(&root, &env, &request, rel, *hits);
    }
    Ok(code)
}

/// `cmd_passages` over the store at `root`.
fn answer(root: &Path, request: &Request, env: &Env) -> Result<Printed, Deferral> {
    if tokenize(&request.query).is_empty() {
        return usage_error(env);
    }
    let literature = notes::literature_rels(root)
        .or_else(|_| cli::unported("a note file Python cannot stat (`cannot read passages`)"))?;
    let rel = match notes::resolve_note(root, &request.path, true) {
        Resolved::One(_, rel) => Some(rel),
        Resolved::None => None,
        Resolved::Many(found) => {
            let listed = found
                .iter()
                .take(AMBIGUOUS_LISTED)
                .fold(String::new(), |acc, rel| acc + rel + "\n");
            return Ok(Printed::refuse(
                1,
                format!(
                    "ambiguous: {} matches {} notes:\n{listed}",
                    request.path,
                    found.len()
                ),
            ));
        }
    };
    let stem = stem(rel.as_deref().unwrap_or(&request.path))
        .or_unported("a note name whose stem pathlib words differently")?;
    let source = match rel.as_ref().filter(|rel| literature.contains(*rel)) {
        Some(_) => notes::source_text(root, &stem)
            .or_else(|_| cli::unported("a source file Python cannot stat"))?,
        None => None,
    };
    let (Some(rel), Some(source)) = (rel, source) else {
        return Ok(Printed::refuse(1, no_source(&request.path, &stem)));
    };
    let bytes = std::fs::read(&source.path)
        .or_else(|_| cli::unported("a source file Python cannot read"))?;
    let found = notes::passages(
        &String::from_utf8_lossy(&bytes),
        &request.query,
        request.count,
        request.words,
    );
    let shown = format!(".sources/{stem}/{}", source.name);
    let logged = Some((rel, found.windows.len()));
    Ok(if found.windows.is_empty() {
        Printed {
            out: String::new(),
            err: format!("no matching passage in {shown} ({} words)\n", found.total),
            code: 0,
            logged,
        }
    } else {
        let blocks: Vec<String> = found
            .windows
            .iter()
            .map(|w| {
                format!(
                    "== words {}-{} of {} ==\n{}",
                    w.first, w.last, found.total, w.text
                )
            })
            .collect();
        Printed {
            out: format!(
                "source: {shown} ({} words)\n{}\n",
                found.total,
                blocks.join("\n\n")
            ),
            err: String::new(),
            code: 0,
            logged,
        }
    })
}

/// The refusal for a query with no words: `parser.error` prints the usage of `mem` and exits 2.
fn usage_error(env: &Env) -> Result<Printed, Deferral> {
    let terminal = std::io::stdout().is_terminal() || std::io::stderr().is_terminal();
    if terminal || PRINT_VARIABLES.iter().any(|name| env.get(name).is_some()) {
        return cli::unported("a usage error argparse may print differently on this terminal");
    }
    Ok(Printed::refuse(
        2,
        format!("{USAGE}mem: error: query has no searchable words: use letters or digits\n"),
    ))
}

/// `Path(rel).stem`, for a name where `pathlib` and `std` agree.
fn stem(rel: &str) -> Option<String> {
    let name = Path::new(rel).file_name()?.to_str()?;
    if name.starts_with('.') || name.ends_with('.') {
        return None;
    }
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_owned)
}

fn no_source(path: &str, stem: &str) -> String {
    format!(
        "mem: no source text for {path}: looked for a .txt in .sources/{stem}/ (needs a literature note path); \
         `mem fetch-sources {path}` downloads the source when it has a url, and writes a .txt only for a \
         plain-text response or a PDF with pdftotext installed\n"
    )
}

fn log_usage(root: &Path, env: &Env, request: &Request, rel: &str, hits: usize) {
    let int = |n: usize| Json::Int(i64::try_from(n).unwrap_or(i64::MAX));
    let cwd: Option<PathBuf> = std::env::current_dir().ok();
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("passages".into())),
            ("path", Json::Str(rel.to_owned())),
            ("query", Json::Str(request.query.clone())),
            ("count", int(request.count)),
            ("words", int(request.words)),
            ("hits", int(hits)),
        ],
        env,
        &usage::utc_stamp(env),
        cwd.as_deref(),
    );
}

#[cfg(test)]
mod tests;
