//! What the native commands share: the top-level command line (`[--root ROOT] COMMAND ...`), the environments
//! in which Python's own checks must speak first, the clap preamble and the one way output is written (text mode, as Python's `print`: `\n` is `\r\n` on Windows).
//!
//! Environment that hands a call to Python (`MEM_IMPL=python` does so for every command, in `main.rs`):
//!
//! | Variable | Defers | Functions |
//! |---|---|---|
//! | `MEM_SANDBOX=1` | every command | both |
//! | `MEM_TEST_CLOCK=1` with a `MEM_TODAY` that is not a day | every command | both |
//! | `MEM_REQUIRE_PROTOCOL` (any value) | every command but `mem hook` and `history commit --hook`, which check the value (`mem::protocol`) | `defers_for_sandbox_clock_or_protocol` |
//! | `MEM_REQUIRE_PROTOCOL` that Python refuses | `mem hook`, `history commit --hook` | `defers_for_sandbox_clock_or_refused_protocol` |
//!
//! Reading the command line: `show`, `find` and `index` use clap (`parse`), whose inferred long options, `=` forms
//! and help match argparse's for their options; `search` uses clap too, after a hand pre-scan that hands abbreviated
//! options and dash-led values to Python. `confirm`, `remember` and `session-index` parse by hand
//! the exact spellings only (each option written in full, its value in the next word) and hand every other shape to
//! Python: they take values that start with a dash, negative numbers, repeated or abbreviated options, where
//! argparse's abbreviation and prefix rules decide and clap would word or read them differently.

use clap::{ArgMatches, Command, error::ErrorKind};
use mem_core::config::{self, Env};
use mem_core::platform::text_mode;
use std::ffi::OsString;
use std::io::Write;

use mem::protocol;

/// The exit status of a reader that closed the pipe: 128 + SIGPIPE, as `common.broken_pipe_status`.
pub(crate) const BROKEN_PIPE: i32 = 141;

/// `[--root ROOT | --root=ROOT] COMMAND REST...` split into the root and the rest, when COMMAND is one of `names`;
/// `None` for any other shape (an abbreviation of `--root`, a root that looks like an option, another command).
pub(crate) fn split_args<'a>(
    args: &'a [OsString],
    names: &[&str],
) -> Option<(Option<&'a str>, &'a [OsString])> {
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
    names
        .iter()
        .any(|name| word == name)
        .then_some((root, rest))
}

/// 32 lowercase hexadecimal digits from the system's randomness (`uuid.uuid4().hex`).
pub(crate) fn new_group() -> Option<String> {
    use std::fmt::Write as _;
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    }))
}

/// Whether a sandboxed session or a clock pin that is not a day makes Python answer first: a read command prints no
/// date, so a valid pin changes nothing, but `protocol.require` rejects a bad one in its words.
pub(crate) fn defers_for_sandbox_or_clock(env: &Env) -> bool {
    let clock_pinned = env.get("MEM_TEST_CLOCK") == Some("1")
        && env
            .get("MEM_TODAY")
            .is_some_and(|day| !day.is_empty() && !config::is_day(day));
    env.get("MEM_SANDBOX") == Some("1") || clock_pinned
}

/// Whether a protocol-pinned session, a sandboxed one, or a clock pin that is not a day makes Python answer first.
/// Only `mem hook` runs natively under `MEM_REQUIRE_PROTOCOL` (`mem::protocol`): the plugin sets it on every call.
pub(crate) fn defers_for_sandbox_clock_or_protocol(env: &Env) -> bool {
    defers_for_sandbox_or_clock(env) || env.get("MEM_REQUIRE_PROTOCOL").is_some()
}

/// Whether a sandboxed session, a clock pin that is not a day, or a `MEM_REQUIRE_PROTOCOL` that Python refuses (exit
/// 78) makes Python answer first: the commands the plugin starts with the variable set (`protocol::accepted`).
pub(crate) fn defers_for_sandbox_clock_or_refused_protocol(env: &Env) -> bool {
    defers_for_sandbox_or_clock(env) || !protocol::accepted(env)
}

/// Whether every variable of the environment is text: `Env` reads one that is not as unset, where Python keeps its
/// bytes.
pub(crate) fn environment_is_text() -> bool {
    std::env::vars_os().all(|(name, value)| name.to_str().is_some() && value.to_str().is_some())
}

/// What the clap preamble of a command decided.
pub(crate) enum Parsed {
    /// `--help`: the text clap prints (`print_help`), the exit status 0.
    Help(clap::Error),
    Matches(ArgMatches),
    /// A parse error: argparse words it and exits with it, so Python runs the call.
    Defer,
}

/// The words after the command as text; `None` when one is not UTF-8 (argparse reads it as bytes) or is a bare `--`
/// (clap reads it as the end of the options, argparse refuses it as an unrecognized argument).
pub(crate) fn plain_words(rest: &[OsString]) -> Option<Vec<&str>> {
    rest.iter()
        .map(|word| word.to_str().filter(|text| *text != "--"))
        .collect()
}

/// Parses `words` (after the command) with `command`, whose `bin_name` heads the argv clap sees.
pub(crate) fn parse(command: Command, words: &[&str]) -> Parsed {
    let bin = command.get_bin_name().unwrap_or_default().to_owned();
    match command.try_get_matches_from(std::iter::once(bin.as_str()).chain(words.iter().copied())) {
        Ok(matches) => Parsed::Matches(matches),
        Err(error) if error.kind() == ErrorKind::DisplayHelp => Parsed::Help(error),
        Err(_) => Parsed::Defer,
    }
}

/// What `plan` of a clap command settled when it did not hand the call to Python.
pub(crate) enum Step<T> {
    /// Print the help and exit 0.
    Help(clap::Error),
    Run(T),
}

/// Prints the help clap made and returns the exit status.
pub(crate) fn print_help(error: &clap::Error) -> i32 {
    // argparse prints help with `print`: a text-mode stream
    let mut out = std::io::stdout().lock();
    let text = error.render().to_string();
    let _ = out
        .write_all(&text_mode::native(text.as_bytes()))
        .and_then(|()| out.flush());
    0
}

/// Writes `stdout` whole and flushes, then `stderr` (a closed stderr changes nothing); `Err` holds the exit status of
/// a reader that closed standard output, as `common.broken_pipe_status`.
pub(crate) fn emit(stdout: &[u8], stderr: &[u8]) -> Result<(), i32> {
    let mut out = std::io::stdout().lock();
    if out
        .write_all(&text_mode::native(stdout))
        .and_then(|()| out.flush())
        .is_err()
    {
        return Err(BROKEN_PIPE);
    }
    let _ = std::io::stderr()
        .lock()
        .write_all(&text_mode::native(stderr));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{defers_for_sandbox_clock_or_protocol, defers_for_sandbox_or_clock, plain_words};
    use mem_core::config::Env;
    use std::ffi::OsString;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_environment_that_hands_a_call_to_python() {
        let defers = |pairs: &[(&str, &str)]| {
            let env = Env::from_pairs(pairs.iter().copied());
            (
                defers_for_sandbox_or_clock(&env),
                defers_for_sandbox_clock_or_protocol(&env),
            )
        };
        assert_eq!(defers(&[]), (false, false));
        assert_eq!(defers(&[("MEM_SANDBOX", "1")]), (true, true));
        assert_eq!(defers(&[("MEM_SANDBOX", "0")]), (false, false));
        assert_eq!(
            defers(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "tomorrow")]),
            (true, true)
        );
        assert_eq!(
            defers(&[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "2026-12-07")]),
            (false, false)
        );
        assert_eq!(defers(&[("MEM_TODAY", "tomorrow")]), (false, false));
        assert_eq!(defers(&[("MEM_REQUIRE_PROTOCOL", "2")]), (false, true));
    }

    #[test]
    fn words_are_text_and_never_a_bare_double_dash() {
        assert_eq!(plain_words(&os(&["a", "--b"])), Some(vec!["a", "--b"]));
        assert_eq!(plain_words(&os(&["a", "--"])), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_word_that_is_not_text_is_refused() {
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(plain_words(&[OsString::from_vec(vec![0xff])]), None);
    }
}
