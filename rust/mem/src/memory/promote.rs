//! Mirrors `memory_cli/commands/memory/moves.py` (`cmd_promote`).
//!
//! `mem promote`, native for `[--root ROOT] promote [--no] [--done] [--to HANDLE] HANDLE...`, each option given once
//! with its value in the next word (`mem_core::memories::promote`); `cli::canonical` spells `=` forms and
//! abbreviations in full before this parser sees them. Any other option (`--help`), a value that starts with a dash,
//! a parse error, a handle named twice or a call the engine cannot answer like Python before it writes goes to
//! `mem-py` unchanged: the decision is made before the lock and the first write.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, PromoteOptions, promote};
use mem_core::platform::sandbox;
use std::ffi::OsString;

/// The options of a call this binary answers.
#[derive(Default)]
struct Words<'a> {
    no: bool,
    done: bool,
    to: Option<&'a str>,
    handles: Vec<&'a str>,
}

/// The words of a call; `None` for any other shape, for no handle and for handles an option separates (argparse
/// refuses those as unrecognized arguments, in words that differ between Python versions).
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let mut words = Words::default();
    let mut given = rest.iter();
    let mut ended = false;
    while let Some(word) = given.next() {
        let text = word.to_str()?;
        ended |= !words.handles.is_empty() && text.starts_with('-');
        match text {
            "--no" if !words.no => words.no = true,
            "--done" if !words.done => words.done = true,
            "--to" => {
                let value = given.next()?.to_str().filter(|v| !v.starts_with('-'))?;
                words.to.replace(value).is_none().then_some(())?;
            }
            text if text.starts_with('-') => return None,
            _ if ended => return None,
            text => words.handles.push(text),
        }
    }
    (!words.handles.is_empty()).then_some(words)
}

/// Runs `mem promote` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["promote"]).or_not_mine()?;
    let words = parse(rest).or_unparsed(&["promote"], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = HandleCall {
        env: &env,
        cwd: &cwd,
        store,
        handle: "",
        is_global: false,
        because: None,
        approved: false,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    let options = PromoteOptions {
        no: words.no,
        done: words.done,
        to: words.to,
        handles: &words.handles,
    };
    cli::answer(promote(&call, &options))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn the_options_and_the_handles_in_any_order_are_native() {
        let given = argv(&["--no", "a", "m:b", "--done", "--to", "m:g"]);
        let words = parse(&given).expect("native");
        assert_eq!(
            (words.no, words.done, words.to, words.handles),
            (true, true, Some("m:g"), vec!["a", "m:b"])
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["--done"],
            vec!["a", "--no", "--no"],
            vec!["a", "--no", "b"],
            vec!["a", "--to", "g", "b"],
            vec!["a", "--to"],
            vec!["a", "--to", "-x"],
            vec!["a", "--to", "x", "--to", "y"],
            vec!["a", "--to=x"],
            vec!["a", "--don"],
            vec!["--", "a"],
            vec!["-h"],
        ] {
            assert!(parse(&argv(&other)).is_none(), "{other:?}");
        }
    }
}
