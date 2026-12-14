//! Mirrors `memory_cli/commands/split.py` (`cmd_split`).
//!
//! `mem [--root ROOT] synthesis split` is native for `--status`, `--candidate PART TOPIC`, `--preview FILE` and
//! `--apply FILE [--group ID]`, spelled in full with their values in the next word and not starting with a dash
//! (`mem_core::notes::{split_status, split_candidate, split_preview, split_apply}`) and for a bare `--recover`
//! (`mem_core::notes::recover_journal`). `--undo` is named in the hand-over (`left_to_python`); a
//! `--group` without `--apply`, a `=` form, an abbreviation, `--help` and every other shape go to `mem-py`
//! unchanged, decided before the first side effect (argparse's usage errors and help are not reproduced). The four
//! native forms refuse as Python does; what they still hand over is named in `mem_core::notes::split`.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{Deferral, Kind};
use mem_core::notes::{
    SPLIT_FOLDER, SplitApplyRequest, recover_journal, split_apply, split_candidate, split_preview,
    split_status,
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
}

/// A value word: not an option for argparse.
fn value(word: &str) -> bool {
    !word.starts_with('-')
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
        _ => None,
    }
}

/// The options of the exclusive group `--undo` belongs to (`memory_cli/commands/split.py`).
const MODES: [&str; 5] = [
    "--candidate",
    "--preview",
    "--apply",
    "--recover",
    "--status",
];

/// The hand-over for words `parse` did not read, for a line with `--undo` (the classifier's answer stays for any
/// other): another mode beside it is argparse's refusal, a `--group` is a refusal Python words after it opens the
/// store, and `--undo` with its group alone is the undo itself, not ported.
fn left_to_python(rest: &[OsString], held: Deferral) -> Deferral {
    if held.kind != Kind::Unported || !rest.iter().any(|word| word == "--undo") {
        return held;
    }
    let has = |option: &str| rest.iter().any(|word| word == option);
    if MODES.iter().any(|mode| has(mode)) {
        return Deferral::new(
            Kind::ByteExact,
            "argparse refuses two modes of the same call",
        );
    }
    if has("--group") {
        return Deferral::new(
            Kind::Unported,
            "a refusal Python words: --group goes with --apply",
        );
    }
    if rest.len() == 2 {
        return Deferral::new(Kind::Unported, "undoing a split");
    }
    held
}

/// Runs `mem synthesis split` and returns the exit code; `None` when the call is not one this binary answers by
/// itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    let (verb, rest) = rest.split_first().or_not_mine()?;
    if verb != "split" {
        return cli::not_mine();
    }
    let call = parse(rest)
        .or_unparsed(&["synthesis", "split"], rest)
        .map_err(|held| left_to_python(rest, held))?;
    let env = Env::from_process();
    let writes = matches!(call, Call::Recover | Call::Apply { .. });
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
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Call, MODES, left_to_python, parse};
    use crate::cli::argv;
    use mem_core::memories::{Deferral, Kind};

    #[test]
    fn an_undo_is_named_in_the_hand_over() {
        let unported = || Deferral::new(Kind::Unported, "generic");
        let undo = argv(&["--undo", "abc"]);
        assert!(parse(&undo).is_none());
        assert_eq!(left_to_python(&undo, unported()).why, "undoing a split");
        let refused = Deferral::new(Kind::ByteExact, "usage");
        assert_eq!(left_to_python(&undo, refused.clone()), refused);
        assert_eq!(
            left_to_python(&argv(&["--group"]), unported()).why,
            "generic"
        );
        assert_eq!(
            left_to_python(&argv(&["--undo", "abc", "--bogus"]), unported()).why,
            "generic"
        );
    }

    #[test]
    fn an_undo_beside_another_mode_or_a_group_is_a_refusal() {
        let unported = || Deferral::new(Kind::Unported, "generic");
        for mode in MODES {
            let held = left_to_python(&argv(&["--undo", "abc", mode]), unported());
            assert_eq!(held.kind, Kind::ByteExact, "{mode}");
        }
        let held = left_to_python(&argv(&["--undo", "abc", "--group", "g"]), unported());
        assert_eq!(
            (held.kind, held.why.as_ref()),
            (
                Kind::Unported,
                "a refusal Python words: --group goes with --apply"
            )
        );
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
            argv(&["--preview", "p.json", "--group", "g"]),
            argv(&["--preview=p.json"]),
            argv(&["--apply"]),
            argv(&["--apply", "p.json", "--group"]),
            argv(&["--apply", "p.json", "--group", "-g"]),
            argv(&["--apply", "p.json", "--group", "a", "--group", "b"]),
            argv(&["--apply", "p.json", "--undo", "g"]),
            argv(&["--appl", "p.json"]),
            argv(&["--recover", "--recover"]),
            argv(&["--recover", "--status"]),
            argv(&["--status", "--group", "x"]),
            argv(&["--help"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
