//! What the native commands share: the top-level command line (`[--root ROOT] COMMAND ...`) and the environments
//! in which Python's own checks must speak first.

use mem_core::config::{self, Env};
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

/// Whether a sandboxed session or a clock pin that is not a day makes Python answer first: a read command prints no
/// date, so a valid pin changes nothing, but `protocol.require` rejects a bad one in its words.
pub(crate) fn sandboxed_or_clock_pinned(env: &Env) -> bool {
    let clock_pinned = env.get("MEM_TEST_CLOCK") == Some("1")
        && env
            .get("MEM_TODAY")
            .is_some_and(|day| !day.is_empty() && !config::is_day(day));
    env.get("MEM_SANDBOX") == Some("1") || clock_pinned
}

/// Whether a protocol-pinned session, a sandboxed one, or a clock pin that is not a day makes Python answer first.
/// Only `mem hook` runs natively under `MEM_REQUIRE_PROTOCOL` (`hook::protocol`): the plugin sets it on every call.
pub(crate) fn deferred_to_python(env: &Env) -> bool {
    sandboxed_or_clock_pinned(env) || env.get("MEM_REQUIRE_PROTOCOL").is_some()
}
