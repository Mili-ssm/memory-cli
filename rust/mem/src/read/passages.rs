//! Mirrors `memory_cli/commands/read.py` (`cmd_passages`).
//!
//! `mem passages PATH QUERY`, native: the windows of a literature note's local source text that best match the query,
//! in the words of the Python engine. As `related.rs`, the binary prints only what Python prints and hands any other
//! call over unchanged: an argument clap and argparse read differently, a `--count` or `--words` argparse's `int()`
//! reads differently (or past the machine's range), a note name that is not UTF-8, a source name that is not UTF-8 where
//! the streams do not escape it, a store
//! whose files Python would fail on (`mem: cannot read passages: ...` carries the operating system's text), and the
//! usage error of a query with no words while the terminal could change how argparse prints it (`COLUMNS`, colour
//! variables, a terminal on stdout or stderr).
//!
//! Every line is gathered before any is written, so a call that turns out to need Python has printed nothing; the
//! usage line follows a call that printed.

use crate::cli::{self, Handled, OrDefer, Parsed};
use crate::stdin::{self, Errors};
use clap::{Arg, Command};
use mem_core::config::Env;
use mem_core::files;
use mem_core::memories::{Deferral, tokenize};
use mem_core::notes::{self, Resolved};
use mem_core::platform::WINDOWS;
use mem_core::py::json::surrogate_of;
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const DEFAULT_COUNT: usize = 5;
const DEFAULT_WORDS: usize = 500;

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
    let raw_names =
        env.get("PYTHONIOENCODING").is_none() && stdin::errors(&env) == Some(Errors::Escape);
    let printed = answer(&root, &request, raw_names)?;
    let code = cli::finish(
        &printed_bytes(&printed.out, Stream::Out),
        &printed_bytes(&printed.err, Stream::Err),
        printed.code,
    );
    if let Some((rel, hits)) = &printed.logged {
        log_usage(&root, &env, &request, rel, *hits);
    }
    Ok(code)
}

/// `cmd_passages` over the store at `root`.
fn answer(root: &Path, request: &Request, raw_names: bool) -> Result<Printed, Deferral> {
    if tokenize(&request.query).is_empty() {
        return usage_error();
    }
    let literature = notes::literature_rels(root)
        .or_else(|_| cli::unported("a note file Python cannot stat (`cannot read passages`)"))?;
    let rel = match notes::resolve_note(root, &request.path, true) {
        Resolved::One(_, rel) => Some(rel),
        Resolved::None => None,
        Resolved::Many(found) => {
            return Ok(Printed::refuse(
                1,
                notes::ambiguous_text(&request.path, &found),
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
    // Python prints the raw byte of an invalid source name where its streams escape it; the note's own name also
    // reaches the usage log and the refusals, which this port holds no other way
    if files::has_stand_in(&rel) || files::has_stand_in(&stem) {
        return cli::unported("a note name that is not UTF-8");
    }
    if files::has_stand_in(&source.name) && !raw_names {
        return cli::unported(
            "a source name that is not UTF-8, where Python's streams do not escape it",
        );
    }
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

/// The refusal for a query with no words: `parser.error` prints the usage of `mem`, whose layout argparse changes
/// between Python versions (and with the terminal and its variables), so Python words it.
fn usage_error() -> Result<Printed, Deferral> {
    cli::byte_exact(
        "a usage error argparse words with a usage that changes with the Python version",
    )
}

/// `Path(rel).stem` as Python 3.12's `pathlib` words it (3.14 changed a trailing dot): the last component, cut at its
/// last dot unless that dot is its first or its last character. `None` where Windows separators or drives would decide.
fn stem(rel: &str) -> Option<String> {
    if WINDOWS && rel.contains(['\\', ':']) {
        return None;
    }
    let name = rel
        .split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or("");
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => &name[..dot],
        _ => name,
    };
    Some(stem.to_owned())
}

/// Text as a stream prints it when it holds the stand-in of an invalid byte (a name that is not UTF-8): standard
/// output writes the byte (`surrogateescape`), standard error spells the lone surrogate (`backslashreplace`).
fn printed_bytes(text: &str, stream: Stream) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match (surrogate_of(c), stream) {
            (Some(lone), Stream::Out) => out.push(u8::try_from(lone - 0xdc00).unwrap_or(b'?')),
            (Some(lone), Stream::Err) => out.extend(format!("\\u{lone:04x}").bytes()),
            (None, _) => out.extend(c.encode_utf8(&mut [0; 4]).bytes()),
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Stream {
    Out,
    Err,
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
