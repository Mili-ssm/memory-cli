//! Mirrors `memory_cli/commands/install.py` (`cmd_install_command`, `_remove_one`, `_is_ours`).
//!
//! `mem install-command [--remove] [--bin-dir DIR]`, native with each option spelled in full, its value in the
//! next word and not starting with a dash. Without `--remove` it refuses (exit 2); with it, every launcher an older
//! plugin wrote is tried in order and deleted when its second line is the marker. `--help`, `=` forms, abbreviations,
//! stray words, a `~user` directory and a path Python would print differently go to `mem-py` unchanged, before the
//! first removal; on Windows so does a read-only launcher, which `std` deletes and Python does not.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::platform::text_mode;
use mem_core::py;
use std::ffi::OsString;
use std::fmt::Write;
use std::path::{Path, PathBuf};

const MARKER: &str = "# agent-memory launcher (mem install-command)";
/// The launchers an older plugin wrote, in the order they are tried.
const LAUNCHERS: [&str; 3] = ["mem", "mem-research", "mem-synthesize"];
const REFUSAL: &str = "mem: install-command no longer creates launchers; install the CLI with: uv tool install memory-cli\n";

#[derive(Debug, PartialEq, Eq)]
struct Request<'a> {
    remove: bool,
    bin_dir: Option<&'a str>,
}

/// The options of the call; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Request<'_>> {
    let mut request = Request {
        remove: false,
        bin_dir: None,
    };
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--remove" => request.remove = true,
            "--bin-dir" => {
                let value = words.next()?.to_str()?;
                request.bin_dir = Some(value);
            }
            _ => return None,
        }
    }
    Some(request)
}

/// `lines[1] == MARKER` of `text.splitlines()`: a launcher carries the marker on its second line.
fn carries_marker(text: &str) -> bool {
    py::splitlines(text).get(1) == Some(&MARKER)
}

/// `_is_ours`: a regular reading of a file, not a link, UTF-8 text with the marker on its second line.
fn is_ours(path: &Path) -> bool {
    if files::is_link(path) {
        return false;
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|text| carries_marker(&text))
}

/// What a launcher's removal printed, in Python's order, and whether it failed.
#[derive(Default)]
struct Report {
    out: String,
    err: String,
    failed: bool,
}

/// `strerror` of a failed `unlink` (on Windows Python trims the final dot of the system's text).
fn strerror(error: &std::io::Error) -> String {
    let text = files::os_message(error);
    if cfg!(windows) {
        text.trim_end_matches('.').to_owned()
    } else {
        text
    }
}

/// `_remove_one`: deletes `target` (printed as `shown`) when it is ours.
fn remove_one(target: &Path, shown: &str, report: &mut Report) {
    let exists = target.exists() || files::is_link(target);
    if exists && !is_ours(target) {
        let _ = writeln!(
            report.err,
            "mem: {shown} exists and is not an agent-memory launcher; left untouched"
        );
        return;
    }
    if exists && let Err(error) = std::fs::remove_file(target) {
        let _ = writeln!(
            report.err,
            "mem: could not remove {shown}: {}",
            strerror(&error)
        );
        report.failed = true;
        return;
    }
    let verb = if exists {
        "removed"
    } else {
        "nothing to remove at"
    };
    let _ = writeln!(report.out, "{verb} {shown}");
}

/// Each launcher's path and its printed form; `Err` says why one of them cannot be judged.
fn targets(bin_dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    LAUNCHERS
        .iter()
        .map(|name| {
            let target = bin_dir.join(name);
            let shown = cli::shown(&target);
            if files::stat_raises(Path::new(&shown)) {
                return Err(format!("cannot look at {shown}: check its permissions."));
            }
            if cfg!(windows)
                && std::fs::symlink_metadata(&target).is_ok_and(|m| m.permissions().readonly())
            {
                return Err(format!(
                    "{shown} is read-only: clear the attribute and run again."
                ));
            }
            Ok((target, shown))
        })
        .collect()
}

/// The directory of `--bin-dir` (`expanduser`), or of `~/.local/bin` without it; `None` for a form this port does
/// not expand.
fn bin_dir(request: &Request<'_>, env: &Env) -> Option<PathBuf> {
    match request.bin_dir.filter(|raw| !raw.is_empty()) {
        Some(raw) => config::expand_user(raw, env).ok(),
        None => Some(
            config::expand_user("~", env)
                .ok()?
                .join(".local")
                .join("bin"),
        ),
    }
}

/// Runs `mem install-command` and returns its exit code.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (_root, rest) = cli::split_args(args, &["install-command"]).or_not_mine()?;
    let request = parse(rest).or_unparsed(&["install-command"], rest)?;
    if !request.remove {
        text_mode::write_stderr(REFUSAL);
        return Ok(2);
    }
    let Some(dir) = bin_dir(&request, &Env::from_process()) else {
        return Ok(cli::refuse(
            "the launcher folder cannot be found: HOME is unset or not text, or --bin-dir names another user's home.",
        ));
    };
    let launchers = match targets(&dir) {
        Ok(launchers) => launchers,
        Err(why) => return Ok(cli::refuse(&why)),
    };
    let mut report = Report::default();
    for (target, shown) in &launchers {
        remove_one(target, shown, &mut report);
    }
    text_mode::write_stdout(&report.out);
    text_mode::write_stderr(&report.err);
    Ok(i32::from(report.failed))
}

#[cfg(test)]
mod tests {
    use super::{Request, carries_marker, parse};
    use crate::cli::argv;

    #[test]
    fn the_options_in_full_and_once_are_read() {
        assert_eq!(
            parse(&argv(&["--bin-dir", "x", "--remove"])),
            Some(Request {
                remove: true,
                bin_dir: Some("x")
            })
        );
        assert_eq!(
            parse(&argv(&[])),
            Some(Request {
                remove: false,
                bin_dir: None
            })
        );
    }

    #[test]
    fn a_repeated_option_keeps_the_last_as_argparse_does() {
        let words = argv(&["--remove", "--remove", "--bin-dir", "a", "--bin-dir", "b"]);
        let request = parse(&words);
        assert_eq!(
            request,
            Some(Request {
                remove: true,
                bin_dir: Some("b")
            })
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            &["--help"][..],
            &["--bin-dir"],
            &["--bin-dir=a"],
            &["--rem"],
            &["stray"],
        ] {
            assert!(parse(&argv(other)).is_none(), "{other:?}");
        }
    }

    #[test]
    fn the_marker_must_be_the_second_line_as_splitlines_counts() {
        let marker = super::MARKER;
        assert!(carries_marker(&format!("#!/bin/sh\n{marker}\nexit\n")));
        assert!(carries_marker(&format!(
            "#!/bin/sh\r\n{marker}\r\nexit\r\n"
        )));
        assert!(carries_marker(&format!("a\u{2028}{marker}")));
        assert!(!carries_marker(&format!("{marker}\n")));
        assert!(!carries_marker(&format!("a\nb\n{marker}\n")));
        assert!(!carries_marker(&format!("a\n{marker} \n")));
    }
}
