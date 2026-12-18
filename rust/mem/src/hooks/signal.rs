//! Mirrors `memory_cli/commands/hooks.py` (`cmd_signal`, `_signal_input`, `_signal_log`, `_signal_print`).
//!
//! `mem signal [--hook]`, native. Without `--hook` the brief is standard input and the signal block is printed (nothing
//! when no memory is strongly related). With `--hook` the input is a `PreToolUse` hook's JSON: for an `Agent` call with
//! a text `prompt` the hook log gets one line (`hook`, `ms`, `strong`, `possible`, `subagent_type`, `words`) and, when
//! a memory is strongly related, the JSON that appends the block to the prompt (`updatedInput`) is printed. Every
//! other input is silent. The command never fails and writes nothing but that log line: no usage line, no lock.
//!
//! The related memories are those of the project of the hook's `cwd` and the global folder
//! (`mem_core::session::signal`).
//!
//! Handed over to `mem-py` before standard input is read: a non-text environment, a store the port cannot resolve, a
//! parse error or any option shape but the exact `--hook`, Windows, a current folder that is gone, and a terminal on
//! standard input. After the read (`main` runs `mem-py` with the kept bytes on its standard input), before anything is
//! logged or printed: bytes Python would decode differently; JSON only Python holds (an integer past 128 bits, a lone
//! surrogate escape, nesting past the model's bound); a `cwd` Python's `Path` would spell differently; a project
//! whose memory folder this port cannot locate (a link found by remote, an unreachable linked folder); a non-ASCII
//! character beside a memory handle in the brief whose `\w` class this port lacks; a memory handle that is not text;
//! and, without `--hook`, a block that is not ASCII (Python prints it in the encoding of its standard output).
//!
//! `--help` comes from clap.

use super::hook::{gone_folder, payload};
use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use clap::{Arg, ArgAction, Command};
use mem_core::config::{Env, today};
use mem_core::memories::{Deferral, Kind};
use mem_core::platform::WINDOWS;
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::py::json::{Mode, surrogate_of};
use mem_core::session::signal::{self, Request};
use mem_core::usage::{Json, hook_log};
use std::ffi::OsString;
use std::time::Instant;

/// The BOM as a character: the text of `sys.stdin` keeps it, and `json.load` refuses it.
const BOM: char = '\u{feff}';

fn command() -> Command {
    Command::new("signal")
        .bin_name("mem signal")
        .about("print the records related to a brief read from standard input")
        .disable_version_flag(true)
        .arg(
            Arg::new("hook")
                .long("hook")
                .action(ArgAction::SetTrue)
                .help("read a PreToolUse hook's JSON from standard input and print the brief with the signal appended"),
        )
}

/// What the words after `signal` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Signal { hook: bool },
}

/// `None` for every shape argparse words itself: an abbreviated or repeated option, stray words, `--`.
fn parse(words: &[&str]) -> Option<Asked> {
    match words {
        ["-h" | "--help"] => Some(Asked::Help),
        [] => Some(Asked::Signal { hook: false }),
        ["--hook"] => Some(Asked::Signal { hook: true }),
        _ => None,
    }
}

/// What `mem signal WORDS...` asks, `None` when Python must answer it before anything is read.
fn plan(rest: &[OsString]) -> Option<Asked> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    parse(&words)
}

/// What a hook's tool input contributes beyond the brief.
#[derive(Debug, PartialEq)]
struct Tool {
    /// The tool input, key by key in the order it came.
    input: Vec<(String, PyValue)>,
    /// The hook's `cwd` when it is text.
    cwd: Option<String>,
}

/// The brief a signal is for (`_SignalInput`), and with `--hook` the tool input it came in.
#[derive(Debug, PartialEq)]
struct Given {
    brief: String,
    tool: Option<Tool>,
}

/// `_signal_input`: `None` when there is no brief to signal (not an `Agent` call, an empty brief, input that is no
/// JSON object).
///
/// # Errors
/// The reason a hook's JSON is left to Python: it holds what Python reads and this port does not.
fn given(hook: bool, text: String) -> Result<Option<Given>, &'static str> {
    if !hook {
        return Ok((!mem_core::py::strip(&text).is_empty()).then_some(Given {
            brief: text,
            tool: None,
        }));
    }
    if text.starts_with(BOM) {
        return Ok(None); // `json.load` refuses the mark
    }
    let data = match parse_value(&text) {
        Ok(Some(data)) => data,
        Ok(None) => return Ok(None),
        Err(beyond) => return Err(beyond.0),
    };
    let (Some(PyValue::Str(name)), Some(PyValue::Dict(input))) =
        (data.get("tool_name"), data.get("tool_input"))
    else {
        return Ok(None);
    };
    let Some(PyValue::Str(brief)) = data.get("tool_input").and_then(|i| i.get("prompt")) else {
        return Ok(None);
    };
    if name != "Agent" || mem_core::py::strip(brief).is_empty() {
        return Ok(None);
    }
    Ok(Some(Given {
        brief: brief.clone(),
        tool: Some(Tool {
            input: input.clone(),
            cwd: data
                .get("cwd")
                .and_then(PyValue::as_text)
                .map(str::to_owned),
        }),
    }))
}

/// `_signal_print`: the bytes printed for a non-empty `block`.
fn printed(given: &Given, block: &str) -> Vec<u8> {
    let Some(tool) = &given.tool else {
        return format!("{block}\n").into_bytes();
    };
    let prompt = PyValue::Str(format!("{}\n\n{block}", given.brief));
    let updated = tool
        .input
        .iter()
        .map(|(key, value)| match key.as_str() {
            "prompt" => (key.clone(), prompt.clone()),
            _ => (key.clone(), value.clone()),
        })
        .collect();
    let output = PyValue::Dict(vec![(
        "hookSpecificOutput".to_owned(),
        PyValue::Dict(vec![
            (
                "hookEventName".to_owned(),
                PyValue::Str("PreToolUse".to_owned()),
            ),
            ("updatedInput".to_owned(), PyValue::Dict(updated)),
        ]),
    )]);
    format!("{}\n", output.dumps(Mode::Ascii)).into_bytes()
}

/// The tool input's `subagent_type` when it is text.
fn subagent_type(tool: &Tool) -> Option<&str> {
    tool.input
        .iter()
        .find(|(key, _)| key == "subagent_type")
        .and_then(|(_, value)| value.as_text())
}

/// `_signal_log`: the hook log entry of a signal.
fn entry(
    given: &Given,
    tool: &Tool,
    strong: usize,
    possible: usize,
    started: Instant,
) -> Vec<(&'static str, Json)> {
    let count = |n: usize| Json::Int(i64::try_from(n).unwrap_or(i64::MAX));
    let subagent_type = subagent_type(tool);
    vec![
        ("hook", Json::Str("signal".to_owned())),
        (
            "ms",
            Json::Int(i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)),
        ),
        ("strong", count(strong)),
        ("possible", count(possible)),
        (
            "subagent_type",
            subagent_type.map_or(Json::Null, |kind| Json::Str(kind.to_owned())),
        ),
        ("words", count(mem_core::py::word_count(&given.brief))),
    ]
}

/// Whether the brief, the block or the logged subagent type holds what Python holds differently, or what it prints in
/// the encoding of its standard output (without `--hook`, a block that is not ASCII).
fn held_differently(given: &Given, block: &str) -> bool {
    let kind = given
        .tool
        .as_ref()
        .and_then(|tool| subagent_type(tool))
        .unwrap_or_default();
    has_stand_in(&given.brief)
        || has_stand_in(block)
        || has_stand_in(kind)
        || (given.tool.is_none() && !block.is_ascii())
}

/// Whether `text` holds a stand-in character of an invalid file-name byte, which Python holds as a lone surrogate.
fn has_stand_in(text: &str) -> bool {
    text.chars().any(|c| surrogate_of(c).is_some())
}

/// Runs `mem signal` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["signal"]).or_not_mine()?;
    let env = Env::from_process();
    let hook = match plan(rest).or_unparsed(&["signal"], rest)? {
        Asked::Help => return Ok(cli::help(command())),
        Asked::Signal { hook } => hook,
    };
    let store = cli::resolve_store(root_arg, &env)?;
    if !cli::environment_is_text() || WINDOWS {
        return cli::unported("an environment or platform this port does not read"); // before standard input is read
    }
    let started = Instant::now();
    let bytes = stdin::read_all().or_unported("a standard input this port cannot read")?;
    let text = stdin::stream_text(bytes, &env)
        .or_unported("standard input this port does not decode as Python does")?;
    let given = given(hook, text).map_err(|why| Deferral::new(Kind::Unported, why))?;
    let Some(given) = given else {
        return Ok(0);
    };
    let named = given.tool.as_ref().and_then(|tool| tool.cwd.as_deref());
    if payload::named_folder_is_gone(named) {
        gone_folder("signal"); // Python fails here and says nothing; the line names the cause
        return Ok(0);
    }
    let current = std::env::current_dir().unwrap_or_default();
    let cwd = payload::folder_named(named, &current)
        .or_unported("a hook folder Python spells differently")?;
    let (strong, possible) = signal::related(
        &Request {
            cwd: &cwd,
            env: &env,
            store: store.as_deref(),
            today: &today(&env),
        },
        &given.brief,
    )
    .map_err(|why| Deferral::new(Kind::Unported, why.0))?;
    let block = signal::text(&strong, &possible);
    let output = if block.is_empty() {
        Vec::new()
    } else {
        printed(&given, &block)
    };
    if held_differently(&given, &block) {
        return cli::unported("text Python holds differently from this port");
    }
    if let Some(tool) = &given.tool {
        hook_log::append(
            &env,
            &entry(&given, tool, strong.len(), possible.len(), started),
        );
    }
    Ok(cli::finish(&output, b"", 0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, Given, PyValue, Tool, command, given, parse, plan, printed};
    use clap::error::ErrorKind;
    use std::ffi::OsString;

    #[test]
    fn only_the_exact_spellings_are_native() {
        assert_eq!(parse(&[]), Some(Asked::Signal { hook: false }));
        assert_eq!(parse(&["--hook"]), Some(Asked::Signal { hook: true }));
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        assert_eq!(parse(&["--help"]), Some(Asked::Help));
        for words in [
            vec!["--ho"],
            vec!["--hook=1"],
            vec!["--hook", "--hook"],
            vec!["--hook", "-h"],
            vec!["--"],
            vec!["extra"],
        ] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
        assert!(plan(&[OsString::from("--hook")]).is_some());
    }

    #[test]
    fn help_names_the_hook_option() {
        let error = command()
            .try_get_matches_from(["mem signal", "--help"])
            .expect_err("help is an error value");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("--hook"));
    }

    fn hook(json: &str) -> Result<Option<Given>, &'static str> {
        given(true, json.to_owned())
    }

    #[test]
    fn a_brief_is_standard_input_or_the_prompt_of_an_agent_call() {
        assert_eq!(
            given(false, " x\n".to_owned()),
            Ok(Some(Given {
                brief: " x\n".to_owned(),
                tool: None
            }))
        );
        assert_eq!(given(false, " \u{1c}\n".to_owned()), Ok(None));
        let found =
            hook(r#"{"tool_name": "Agent", "cwd": "/w", "tool_input": {"prompt": "p", "n": 1}}"#)
                .expect("read")
                .expect("a brief");
        assert_eq!(found.brief, "p");
        assert_eq!(
            found.tool,
            Some(Tool {
                input: vec![
                    ("prompt".to_owned(), PyValue::Str("p".to_owned())),
                    ("n".to_owned(), PyValue::Int(1)),
                ],
                cwd: Some("/w".to_owned()),
            })
        );
    }

    #[test]
    fn every_other_hook_input_is_silent_and_json_only_python_holds_is_not() {
        for json in [
            "",
            "[1]",
            "{",
            "\u{feff}{}",
            r#"{"tool_name": "Bash", "tool_input": {"prompt": "p"}}"#,
            r#"{"tool_name": "Agent", "tool_input": "p"}"#,
            r#"{"tool_name": "Agent", "tool_input": {"prompt": 3}}"#,
            r#"{"tool_name": "Agent", "tool_input": {"prompt": "  \n"}}"#,
            r#"{"tool_name": "Agent", "tool_input": {}}"#,
        ] {
            assert_eq!(hook(json), Ok(None), "{json}");
        }
        assert!(hook(r#"{"tool_name": "Agent", "tool_input": {"prompt": "\ud800"}}"#).is_err());
        assert_eq!(hook("NaN"), Ok(None));
    }

    #[test]
    fn the_prompt_keeps_its_place_and_the_rest_of_the_input_its_value() {
        let found = hook(
            r#"{"tool_name": "Agent", "tool_input": {"a": 1.5, "prompt": "pé", "z": [null]}}"#,
        )
        .expect("read")
        .expect("a brief");
        assert_eq!(
            String::from_utf8(printed(&found, "B")).expect("text"),
            "{\"hookSpecificOutput\": {\"hookEventName\": \"PreToolUse\", \"updatedInput\": {\"a\": 1.5, \
             \"prompt\": \"p\\u00e9\\n\\nB\", \"z\": [null]}}}\n"
        );
        let plain = given(false, "x".to_owned())
            .expect("read")
            .expect("a brief");
        assert_eq!(printed(&plain, "B"), b"B\n");
    }
}
