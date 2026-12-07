//! `mem __session-notices`: a hidden, test-only entry for the differential test (`tests/parity/test_session_notices.py`).
//! It prints the canonical JSON of the notice lines of a session start from its working folder, and of the store's
//! lines, or why it leaves the case to Python. Not in `--help`, not a supported command.
//!
//! ```text
//! mem __session-notices --today D [--root DIR]
//! ```

use mem_core::config::Env;
use mem_core::config::now;
use mem_core::files::escape_json;
use mem_core::py::dates::iso_date;
use mem_core::session::{Request, notices};
use serde_json::json;
use std::ffi::OsString;
use std::path::PathBuf;

/// The command word of the entry.
pub(super) const COMMAND: &str = "__session-notices";

const USAGE: &str = "usage: mem __session-notices --today D [--root DIR]";

fn parse(args: &[OsString]) -> Option<(String, Option<PathBuf>)> {
    let (mut today, mut root) = (None, None);
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--today" => {
                let value = words.next()?.to_str()?;
                today = Some(iso_date(value).ok().filter(|d| d == value)?);
            }
            "--root" => root = Some(PathBuf::from(words.next()?)),
            _ => return None,
        }
    }
    Some((today?, root))
}

/// Runs `__session-notices` with the arguments after the command word and returns the exit code.
pub(super) fn run(args: &[OsString]) -> i32 {
    let Some((today, root)) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let env = Env::from_process();
    let Ok(cwd) = std::env::current_dir() else {
        eprintln!("{USAGE}");
        return 2;
    };
    let request = Request {
        cwd: &cwd,
        env: &env,
        store: root.as_deref(),
        today: &today,
        now: now(&env),
    };
    let output = match notices(&request) {
        Err(why) => json!({"unsupported": why.0}),
        Ok(found) => json!({"unsupported": null, "notice": found.notice, "store": found.store_due}),
    };
    println!("{}", escape_json(&output.to_string()));
    0
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    #[test]
    fn today_is_required_and_a_real_day() {
        let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(parse(&args(&["--root", "x"])).is_none());
        assert!(parse(&args(&["--today", "2026-13-05"])).is_none());
        let (day, root) = parse(&args(&["--today", "2026-12-05", "--root", "r"])).expect("parsed");
        assert_eq!((day.as_str(), root.is_some()), ("2026-12-05", true));
    }
}
