//! Mirrors `memory_cli/commands/memory/marks.py` (`cmd_confirm`).
//!
//! `mem confirm` and `mem observe`, native for `[--root ROOT] confirm|observe HANDLE [--global] [--by-owner]
//! [--until DATE] [--for SPAN] [--source TEXT] [--note TEXT] [--outcome WORD] [--seen-on DATE]`, each option given
//! once and spelled in full with its value in the next word: count one more observation of a memory
//! (`mem_core::memories::confirm`; `--option=value` is read too). Any other option (`--help`), a value that starts with a
//! dash in the next word, a parse error, an abbreviated option or a call the engine cannot answer like Python before it writes goes to
//! `mem-py` unchanged: the decision is made before the lock and the first write, so the Python engine runs the
//! command from the start.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{Call, ConfirmOptions, confirm};
use mem_core::platform::sandbox;
use std::ffi::OsString;

const COMMANDS: [&str; 2] = ["confirm", "observe"];

/// The handle, whether `--global` was given and the other options; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<(&str, bool, ConfirmOptions<'_>)> {
    let mut handle = None;
    let mut is_global = false;
    let mut options = ConfirmOptions::default();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        // `--name=value` is the option with its value in the word, whatever the value starts with
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (word, None),
        };
        let slot = match name {
            "--global" | "--by-owner" => {
                if inline.is_some() {
                    return None;
                }
                if name == "--global" {
                    is_global = true;
                } else {
                    options.by_owner = true;
                }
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
        let value = match inline {
            Some(value) => value,
            None => words
                .next()?
                .to_str()
                .filter(|text| !text.starts_with('-'))?,
        };
        if slot.replace(value).is_some() {
            return None;
        }
    }
    Some((handle?, is_global, options))
}

/// Runs `mem confirm` / `mem observe` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))
        .or_not_mine()?;
    let (handle, is_global, options) = parse(rest).or_unparsed(&[command], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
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
        sandboxed: sandbox::active(&env),
    };
    cli::answer(confirm(&call))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn a_handle_the_flags_and_their_values_are_native() {
        let plain = argv(&["m:a"]);
        let (handle, is_global, options) = parse(&plain).expect("native");
        assert_eq!((handle, is_global, options.by_owner), ("m:a", false, false));
        let given = argv(&[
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
        assert!(parse(&argv(&["--source", "x", "a"])).is_some());
        let inline = argv(&["a", "--for=-1d", "--note=-x"]);
        let (_, _, options) = parse(&inline).expect("native");
        assert_eq!((options.span, options.note), (Some("-1d"), Some("-x")));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["a", "b"],
            vec!["a", "--for"],
            vec!["a", "--for=3d", "--for", "4d"],
            vec!["a", "--global=x"],
            vec!["a", "--for", "3d", "--for", "4d"],
            vec!["a", "--note", "-x"],
            vec!["a", "--source", "--global"],
            vec!["a", "--glob"],
            vec!["--", "a"],
            vec!["-h"],
            vec!["-1"],
        ] {
            assert!(parse(&argv(&other)).is_none(), "{other:?}");
        }
    }
}
