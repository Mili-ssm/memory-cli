//! Mirrors `memory_cli/commands/split.py` (`cmd_split`).
//!
//! `mem [--root ROOT] synthesis split` is native for `--status`, `--candidate PART TOPIC`, `--preview FILE`,
//! `--apply FILE [--group ID]` and `--undo GROUP` (with a `--group` too, which is Python's refusal), spelled in full
//! with their values in the next word and not starting with a dash (`mem_core::notes::{split_status,
//! split_candidate, split_preview, split_apply, split_undo}`) and for a bare `--recover`
//! (`mem_core::notes::recover_journal`). Every other shape is not read here; what these forms still hand over is
//! named in `mem_core::notes::split`.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::notes::{
    SPLIT_FOLDER, SplitApplyRequest, recover_journal, split_apply, split_candidate, split_preview,
    split_status, split_undo,
};
use std::ffi::OsString;

/// What the words after `synthesis split` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Call<'a> {
    Status,
    Recover,
    Candidate {
        part: &'a str,
        topic: &'a str,
    },
    Preview {
        file: &'a str,
    },
    Apply {
        file: &'a str,
        group: Option<&'a str>,
    },
    Undo {
        group: &'a str,
    },
    /// `--undo` with a `--group`, which goes with `--apply`.
    GroupWithoutApply,
}

/// A value word: not an option for argparse.
fn value(word: &str) -> bool {
    !cli::is_option(word)
}

fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    match words.as_slice() {
        ["--status"] => Some(Call::Status),
        ["--recover"] => Some(Call::Recover),
        ["--candidate", part, topic] if value(part) && value(topic) => {
            Some(Call::Candidate { part, topic })
        }
        ["--preview", file] if value(file) && !file.is_empty() => Some(Call::Preview { file }),
        ["--apply", file] if value(file) && !file.is_empty() => {
            Some(Call::Apply { file, group: None })
        }
        ["--apply", file, "--group", group] | ["--group", group, "--apply", file]
            if value(file) && !file.is_empty() && value(group) =>
        {
            Some(Call::Apply {
                file,
                group: Some(group),
            })
        }
        ["--undo", undone] if value(undone) && !undone.is_empty() => {
            Some(Call::Undo { group: undone })
        }
        ["--preview" | "--undo", file, "--group", group]
        | ["--group", group, "--preview" | "--undo", file]
            if value(file) && !file.is_empty() && value(group) && !group.is_empty() =>
        {
            Some(Call::GroupWithoutApply)
        }
        _ => None,
    }
}

/// Runs `mem synthesis split` and returns the exit code; `None` when the call is not one this binary answers by
/// itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    let (verb, rest) = rest.split_first().or_not_mine()?;
    if verb != "split" {
        return cli::not_mine();
    }
    if rest.is_empty() {
        return Ok(cli::usage_refusal(
            "give one of --candidate, --preview, --apply, --undo, --recover or --status",
        ));
    }
    let call = parse(rest).or_unparsed(&["synthesis", "split"], rest)?;
    let env = Env::from_process();
    let writes = !matches!(
        call,
        Call::Status | Call::Candidate { .. } | Call::Preview { .. }
    );
    let root = match if writes {
        cli::writable_store_folder(root_arg, &env, "synthesis")
    } else {
        cli::store_folder_refusing(root_arg, &env)
    } {
        Ok(root) => root,
        Err(done) => return done,
    };
    let outcome = match call {
        Call::Status => split_status(&root),
        Call::Recover => recover_journal(Some(&root), SPLIT_FOLDER),
        Call::Candidate { part, topic } => split_candidate(&root, part, topic),
        Call::Preview { file } => split_preview(&root, &env, file, &config::today(&env)),
        Call::Apply { file, group } => split_apply(&SplitApplyRequest {
            env: &env,
            store: Some(&root),
            file,
            group,
            today: &config::today(&env),
            new_group: &cli::new_group,
        }),
        Call::Undo { group } => split_undo(Some(&root), group),
        Call::GroupWithoutApply => return Ok(cli::refuse("--group goes with --apply")),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Call, parse};
    use crate::cli::argv;

    #[test]
    fn an_undo_is_native_and_a_group_beside_it_is_refused() {
        assert_eq!(
            parse(&argv(&["--undo", "g"])),
            Some(Call::Undo { group: "g" })
        );
        for given in [
            argv(&["--undo", "g", "--group", "h"]),
            argv(&["--group", "h", "--undo", "g"]),
        ] {
            assert_eq!(parse(&given), Some(Call::GroupWithoutApply));
        }
    }

    #[test]
    fn the_two_read_forms_are_native() {
        assert!(matches!(parse(&argv(&["--status"])), Some(Call::Status)));
        let call = argv(&["--candidate", "s:a#b", "topic"]);
        assert!(matches!(
            parse(&call),
            Some(Call::Candidate {
                part: "s:a#b",
                topic: "topic"
            })
        ));
    }

    #[test]
    fn a_bare_recover_is_native() {
        assert_eq!(parse(&argv(&["--recover"])), Some(Call::Recover));
    }

    #[test]
    fn preview_and_apply_are_native() {
        assert_eq!(
            parse(&argv(&["--preview", "p.json"])),
            Some(Call::Preview { file: "p.json" })
        );
        assert_eq!(
            parse(&argv(&["--apply", "p.json"])),
            Some(Call::Apply {
                file: "p.json",
                group: None
            })
        );
        for given in [
            argv(&["--apply", "p.json", "--group", "g"]),
            argv(&["--group", "g", "--apply", "p.json"]),
        ] {
            assert_eq!(
                parse(&given),
                Some(Call::Apply {
                    file: "p.json",
                    group: Some("g")
                })
            );
        }
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            argv(&[]),
            argv(&["--status", "--status"]),
            argv(&["--stat"]),
            argv(&["--status=1"]),
            argv(&["--candidate", "s:a#b"]),
            argv(&["--candidate", "-s", "t"]),
            argv(&["--candidate", "s:a#b", "-t"]),
            argv(&["--candidate=s:a#b", "t"]),
            argv(&["--preview"]),
            argv(&["--preview", "-p"]),
            argv(&["--preview", ""]),
            argv(&["--preview=p.json"]),
            argv(&["--apply"]),
            argv(&["--apply", "p.json", "--group"]),
            argv(&["--apply", "p.json", "--group", "-g"]),
            argv(&["--apply", "p.json", "--group", "a", "--group", "b"]),
            argv(&["--apply", "p.json", "--undo", "g"]),
            argv(&["--appl", "p.json"]),
            argv(&["--recover", "--recover"]),
            argv(&["--recover", "--status"]),
            argv(&["--undo"]),
            argv(&["--undo", ""]),
            argv(&["--undo", "g", "--status"]),
            argv(&["--status", "--group", "x"]),
            argv(&["--help"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
