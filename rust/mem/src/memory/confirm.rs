//! Mirrors `memory_cli/commands/memory/marks.py` (`cmd_confirm`).
//!
//! `mem confirm` and `mem observe`, native for `[--root ROOT] confirm|observe HANDLE [--global] [--by-owner]
//! [--until DATE] [--for SPAN] [--source TEXT] [--note TEXT] [--outcome WORD] [--seen-on DATE]`, each option given
//! once and spelled in full with its value in the next word: count one more observation of a memory
//! (`mem_core::memories::confirm`). Any other option (`--help`), a value that starts with a dash, an `=` form, a
//! parse error, an abbreviated option or a call the engine cannot answer like Python before it writes goes to
//! `mem-py` unchanged: the decision is made before the lock and the first write, so the Python engine runs the
//! command from the start.

use crate::cli::{self, BROKEN_PIPE};
use mem_core::config::{self, Env};
use mem_core::memories::{Call, ConfirmOptions, Outcome, confirm};
use std::ffi::OsString;
use std::io::Write;

const COMMANDS: [&str; 2] = ["confirm", "observe"];

/// The handle, whether `--global` was given and the other options; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<(&str, bool, ConfirmOptions<'_>)> {
    let mut handle = None;
    let mut is_global = false;
    let mut options = ConfirmOptions::default();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        let slot = match word {
            "--global" => {
                is_global = true;
                continue;
            }
            "--by-owner" => {
                options.by_owner = true;
                continue;
            }
            "--until" => &mut options.until,
            "--for" => &mut options.span,
            "--source" => &mut options.source,
            "--note" => &mut options.note,
            "--outcome" => &mut options.outcome,
            "--seen-on" => &mut options.seen_on,
            _ if word.starts_with('-') => return None,
            _ => {
                handle.replace(word).is_none().then_some(())?;
                continue;
            }
        };
        let value = words.next()?.to_str()?;
        if value.starts_with('-') || slot.replace(value).is_some() {
            return None;
        }
    }
    Some((handle?, is_global, options))
}

/// Runs `mem confirm` / `mem observe` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))?;
    let (handle, is_global, options) = parse(rest)?;
    let env = Env::from_process();
    if cli::deferred_to_python(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = Call {
        env: &env,
        cwd: &cwd,
        store,
        command,
        handle,
        is_global,
        options,
        today: &today,
    };
    match confirm(&call) {
        Outcome::Defer(_) => None,
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => {
            let mut out = std::io::stdout().lock();
            if out
                .write_all(stdout.as_bytes())
                .and_then(|()| out.flush())
                .is_err()
            {
                return Some(BROKEN_PIPE);
            }
            let _ = std::io::stderr().lock().write_all(stderr.as_bytes());
            Some(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_handle_the_flags_and_their_values_are_native() {
        let plain = words(&["m:a"]);
        let (handle, is_global, options) = parse(&plain).expect("native");
        assert_eq!((handle, is_global, options.by_owner), ("m:a", false, false));
        let given = words(&[
            "--global",
            "a",
            "--by-owner",
            "--until",
            "2027-01-01",
            "--for",
            "3d",
            "--source",
            "session s1",
            "--note",
            "",
            "--outcome",
            "worked",
            "--seen-on",
            "2026-12-01",
        ]);
        let (handle, is_global, options) = parse(&given).expect("native");
        assert_eq!((handle, is_global, options.by_owner), ("a", true, true));
        assert_eq!(
            (options.until, options.span, options.source, options.note),
            (Some("2027-01-01"), Some("3d"), Some("session s1"), Some(""))
        );
        assert_eq!(
            (options.outcome, options.seen_on),
            (Some("worked"), Some("2026-12-01"))
        );
        assert!(parse(&words(&["--source", "x", "a"])).is_some());
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["a", "b"],
            vec!["a", "--for"],
            vec!["a", "--for=3d"],
            vec!["a", "--for", "3d", "--for", "4d"],
            vec!["a", "--note", "-x"],
            vec!["a", "--source", "--global"],
            vec!["a", "--glob"],
            vec!["--", "a"],
            vec!["-h"],
            vec!["-1"],
        ] {
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
