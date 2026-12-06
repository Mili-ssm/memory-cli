//! What the native commands share: the top-level command line (`[--root ROOT] COMMAND ...`) and the environments
//! in which Python's own checks must speak first.

use mem_core::config::Env;
use std::ffi::OsString;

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

/// Whether `text` is a `YYYY-MM-DD` day that exists (year 1 to 9999), the only form `MEM_TODAY` is meant to take.
pub(crate) fn is_day(text: &str) -> bool {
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

/// Whether a sandboxed session or a clock pin that is not a day makes Python answer first: a read command prints no
/// date, so a valid pin changes nothing, but `protocol.require` rejects a bad one in its words.
pub(crate) fn sandboxed_or_clock_pinned(env: &Env) -> bool {
    let clock_pinned = env.get("MEM_TEST_CLOCK") == Some("1")
        && env
            .get("MEM_TODAY")
            .is_some_and(|day| !day.is_empty() && !is_day(day));
    env.get("MEM_SANDBOX") == Some("1") || clock_pinned
}

/// Whether a protocol-pinned session, a sandboxed one, or a clock pin that is not a day makes Python answer first.
/// Only `mem hook` runs natively under `MEM_REQUIRE_PROTOCOL` (`hook::protocol`): the plugin sets it on every call.
pub(crate) fn deferred_to_python(env: &Env) -> bool {
    sandboxed_or_clock_pinned(env) || env.get("MEM_REQUIRE_PROTOCOL").is_some()
}
