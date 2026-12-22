//! Mirrors `memory_cli/commands/hooks.py` (`cmd_session_index`).
//!
//! `mem session-index`, native for the plain call: `[--root ROOT] session-index [--list N]` prints the text that
//! opens a session (`mem-core/session/index.rs`). As `search.rs`, the binary prints only what the Python engine prints
//! and any other call returns `None` and goes to `mem-py` unchanged.
//!
//! The project's entry in the registry and the day's due-count cache (when it is missing or stale) are written here,
//! after every line is gathered, as Python writes them first and prints after.
//!
//! With `--hook` the hook's JSON is read from standard input to its end (as `compact_log` reads it; its `cwd` locates the
//! project) and the hook log line is appended after the registry and the due-count cache. Handed over before standard
//! input is read: a non-text environment, Windows, a current folder that is gone, a terminal on standard input. After
//! the read, with the bytes forwarded to `mem-py` as a child and before anything is written: bytes Python decodes
//! another way, JSON only Python reads, a `cwd` Python's `Path` spells another way, and a plugin-root record that
//! Python would write (`record::is_current`).
//!
//! Left to Python, by design: `MEM_HOST=codex` with no `mem` launcher on PATH where the absolute command Python names
//! cannot be told (`hook/codex.rs`), a parse error, an abbreviated option, a `--list` that is not a plain integer, and whatever `mem-core` returns `Unsupported` for, which names its own reason in the
//! hand-over (Python would print what the port does not reproduce, or rewrite a due-count cache holding floats or
//! numbers serde cannot read). Every line is gathered before any is written, so a call that
//! turns out to need Python has printed nothing.
//!
//! `--help` comes from clap.

use super::hook::codex;
use super::hook::session_index::{log, record};
use super::hook::{payload, post_compact};
use crate::cli;
use crate::cli::{Handled, OrDefer};
use crate::stdin::{self, Held};
use clap::{Arg, ArgAction, Command};
use mem_core::config::Env;
use mem_core::memories::locations::register;
use mem_core::memories::{Deferral, Kind};
use mem_core::py::json::value::{PyValue, parse_value_state};
use mem_core::session::{Index, Started, session_start};
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::time::Instant;

/// The UTF-8 byte order mark.
const BOM: &[u8] = b"\xef\xbb\xbf";

fn command() -> Command {
    Command::new("session-index")
        .bin_name("mem session-index")
        .about("print the text that opens a session: usage rules and counts")
        .disable_version_flag(true)
        .arg(
            Arg::new("hook")
                .long("hook")
                .action(ArgAction::SetTrue)
                .help("read the hook's JSON from standard input (its cwd locates the project) and log the call"),
        )
        .arg(
            Arg::new("list")
                .long("list")
                .value_name("N")
                .help("also list up to N of the project's newest memories"),
        )
}

/// A `--list` value as argparse's `int()` takes it, in the plain form only (an optional sign and ASCII digits); `None`
/// for anything else, which Python judges (spaces, underscores, other scripts' digits, a number past the machine's range).
fn limit_of(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// What the words after `session-index` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Start { hook: bool, limit: i64 },
}

/// `None` for every shape argparse words itself: an option that is not exactly spelled, a value that is not a plain
/// integer, stray words, `--`. `--hook` may come any number of times, as argparse's `store_true` takes it.
fn parse(words: &[&str]) -> Option<Asked> {
    if matches!(words, ["-h" | "--help"]) {
        return Some(Asked::Help);
    }
    let (mut hook, mut limit) = (false, 0);
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let value = match *word {
            "--hook" => {
                hook = true;
                continue;
            }
            "--list" => rest.next()?,
            joined if joined.starts_with("--list=") => &joined["--list=".len()..],
            _ => return None,
        };
        limit = limit_of(value)?;
    }
    Some(Asked::Start { hook, limit })
}

/// What `mem session-index WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Asked> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    parse(&words)
}

/// The hook's JSON object, as far as `session-index` reads it (`cwd` and `source`).
#[derive(Default)]
struct Payload {
    /// The object, when it holds the texts it names.
    map: Option<Map<String, Value>>,
    /// The `source` when it holds a lone surrogate (input that was not UTF-8), which a `Map` cannot.
    lone_source: Option<Vec<u32>>,
}

/// The hook's JSON object from standard input, read as `_hook_input` reads it (nothing for what it takes as `{}`).
/// Whatever this port cannot read as Python does goes to `mem-py` with the bytes read, before anything is written.
fn hook_payload(env: &Env) -> Result<Payload, Deferral> {
    if !cli::environment_is_text() || post_compact::needs_python_here() {
        return cli::unported("an environment or platform this port does not read"); // before standard input is read
    }
    let bytes = stdin::read_all().or_unported("a standard input this port cannot read")?;
    let Some(text) = stdin::python_text(bytes, env) else {
        return not_utf8_payload(bytes, env);
    };
    if bytes.starts_with(BOM) {
        return Ok(Payload::default()); // `json.load` refuses the BOM that `mem hook` drops: `{}`
    }
    let map = payload::object(&text)
        .ok()
        .or_unported("hook JSON only Python reads")?;
    Ok(Payload {
        map,
        lone_source: None,
    })
}

/// [`hook_payload`] for bytes that are not UTF-8: `sys.stdin` raises (`{}`) or reads each bad byte as a lone surrogate.
fn not_utf8_payload(bytes: &[u8], env: &Env) -> Result<Payload, Deferral> {
    let held = stdin::stream_held(bytes, env)
        .or_unported("standard input this port does not decode as Python does")?;
    let points = match held {
        Held::Undecodable => return Ok(Payload::default()), // `json.load` raises `UnicodeDecodeError`, a `ValueError`
        Held::Escaped(points) => points,
        Held::Text(_) => {
            return cli::unported("standard input this port does not decode as Python does");
        }
    };
    let text = stdin::json_text(&points).or_unported("a lone surrogate after a backslash")?;
    let value = match parse_value_state(&text) {
        Ok(Some(value @ PyValue::Dict(_))) => value,
        Ok(_) => return Ok(Payload::default()),
        Err(beyond) => return cli::unported(beyond.0),
    };
    let mut payload = Payload {
        map: Some(Map::new()),
        lone_source: None,
    };
    let map = payload.map.get_or_insert_with(Map::new);
    match value.get("cwd") {
        Some(PyValue::Str(cwd)) => {
            map.insert("cwd".to_owned(), Value::String(cwd.clone()));
        }
        Some(PyValue::LoneStr(_)) => {
            return cli::unported("a project folder named with a lone surrogate");
        }
        _ => {}
    }
    match value.get("source") {
        Some(PyValue::Str(source)) => {
            map.insert("source".to_owned(), Value::String(source.clone()));
        }
        Some(PyValue::LoneStr(points)) => payload.lone_source = Some(points.clone()),
        _ => {}
    }
    Ok(payload)
}

/// Runs `mem session-index` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["session-index"]).or_not_mine()?;
    let env = Env::from_process();
    let (hook, limit) = match plan(rest).or_unparsed(&["session-index"], rest)? {
        Asked::Help => return Ok(cli::help(command())),
        Asked::Start { hook, limit } => (hook, limit),
    };
    let store = cli::resolve_store(root_arg, &env)?;
    let current = cli::current_dir()?;
    let input = if hook {
        hook_payload(&env)?
    } else {
        Payload::default()
    };
    let cwd = payload::project_folder(input.map.as_ref(), &current)
        .or_unported("a project folder Python spells another way")?;
    let began = Instant::now();
    let Started {
        mut text,
        stats,
        registry,
        due_cache,
    } = session_start(&Index {
        cwd: &cwd,
        env: &env,
        store: store.as_deref(),
        limit,
        writes_registry: true,
    })
    .map_err(|why| Deferral::new(Kind::Unported, why.0))?;
    if hook && !record::is_current(&env) {
        return cli::unported("the plugin-root record is due a write"); // Python writes it: before any write here
    }
    text.push_str(
        &codex::mem_note(&env)
            .or_unported("the Codex host's `mem` command this port cannot name")?,
    );
    if let Some(planned) = registry {
        // Python's `register_project` swallows a failed write: the text is printed all the same
        let _ = register::write(&planned);
    }
    if let Some(cache) = due_cache {
        cache.write();
    }
    if hook {
        log::append(
            &env,
            &log::Entry {
                host: if env.get_exact("MEM_HOST") == Some("codex") {
                    "codex"
                } else {
                    "claude"
                },
                source: input
                    .lone_source
                    .as_deref()
                    .map(log::Source::Lone)
                    .or_else(|| payload::source(input.map.as_ref()).map(log::Source::Text)),
                millis: i64::try_from(began.elapsed().as_millis()).unwrap_or(i64::MAX),
                chars: text.chars().count(),
                stats,
            },
        );
    }
    Ok(cli::finish(format!("{text}\n").as_bytes(), b"", 0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, command, limit_of, parse, plan};
    use clap::error::ErrorKind;
    use std::ffi::OsString;

    #[test]
    fn the_words_decide_before_any_store_is_read() {
        let os = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            plan(&os(&["--list", "2"])),
            Some(Asked::Start {
                hook: false,
                limit: 2
            })
        );
        assert_eq!(
            plan(&os(&["--hook"])),
            Some(Asked::Start {
                hook: true,
                limit: 0
            })
        );
    }

    #[test]
    fn a_list_is_a_plain_integer_and_the_last_one_wins() {
        let list = |limit| Some(Asked::Start { hook: false, limit });
        assert_eq!(parse(&[]), list(0));
        assert_eq!(parse(&["--list", "3"]), list(3));
        assert_eq!(parse(&["--list=50"]), list(50));
        assert_eq!(parse(&["--list", "-1"]), list(-1));
        assert_eq!(parse(&["--list", "1", "--list=2"]), list(2));
        let hooked = Some(Asked::Start {
            hook: true,
            limit: 4,
        });
        assert_eq!(parse(&["--hook", "--list", "4", "--hook"]), hooked);
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        assert_eq!(parse(&["--help"]), Some(Asked::Help));
    }

    #[test]
    fn what_argparse_words_itself_is_left_to_python() {
        for words in [
            vec!["--hook=1"],
            vec!["--hoo"],
            vec!["--hook", "-h"],
            vec!["--list"],
            vec!["--list", "x"],
            vec!["--list", "1_0"],
            vec!["--list", " 3"],
            vec!["--list", ""],
            vec!["--list", "99999999999999999999"],
            vec!["--lis", "3"],
            vec!["--l", "3"],
            vec!["--"],
            vec!["extra"],
            vec!["--help", "--list", "2"],
            vec!["--list", "2", "-h"],
        ] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
        assert_eq!(limit_of("+7"), Some(7));
        assert_eq!(limit_of("-"), None);
    }

    #[test]
    fn help_names_both_options() {
        let error = command()
            .try_get_matches_from(["mem session-index", "--help"])
            .expect_err("help is an error value");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        let text = error.to_string();
        assert!(text.contains("--hook") && text.contains("--list <N>"));
    }
}
