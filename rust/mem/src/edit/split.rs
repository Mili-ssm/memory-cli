//! Mirrors `memory_cli/commands/split.py` (`cmd_split`).
//!
//! `mem [--root ROOT] synthesis split` is native for `--status`, `--candidate PART TOPIC`, `--preview FILE` and
//! `--apply FILE [--group ID]`, spelled in full with their values in the next word and not starting with a dash
//! (`mem_core::notes::{split_status, split_candidate, split_preview, split_apply}`). `--undo`, `--recover`, a
//! `--group` without `--apply`, a `=` form, an abbreviation, `--help`, every other shape and every refusal this
//! port does not word go to `mem-py` unchanged, decided before the first side effect.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::Outcome;
use mem_core::notes::{
    SplitApplyRequest, split_apply, split_candidate, split_preview, split_status,
};
use std::ffi::OsString;
use std::fmt::Write;

/// What the words after `synthesis split` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Call<'a> {
    Status,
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

/// 32 lowercase hexadecimal digits from the system's randomness (`uuid.uuid4().hex`).
fn new_group() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    }))
}

/// Runs `mem synthesis split` and returns the exit code; `None` when the call is not one this binary answers by
/// itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    let (verb, rest) = rest.split_first()?;
    if verb != "split" {
        return None;
    }
    let call = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !files::is_dir(&root) {
        return None;
    }
    let outcome = match call {
        Call::Status => split_status(&root),
        Call::Candidate { part, topic } => split_candidate(&root, part, topic),
        Call::Preview { file } => split_preview(&root, &env, file, &config::today(&env)),
        Call::Apply { file, group } => split_apply(&SplitApplyRequest {
            env: &env,
            store: Some(&root),
            file,
            group,
            today: &config::today(&env),
            new_group: &new_group,
        }),
    };
    match outcome {
        Outcome::Defer(_) => None,
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Some(
            cli::emit(stdout.as_bytes(), stderr.as_bytes())
                .err()
                .unwrap_or(code),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Call, parse};
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_two_read_forms_are_native() {
        assert!(matches!(parse(&words(&["--status"])), Some(Call::Status)));
        let call = words(&["--candidate", "s:a#b", "topic"]);
        assert!(matches!(
            parse(&call),
            Some(Call::Candidate {
                part: "s:a#b",
                topic: "topic"
            })
        ));
    }

    #[test]
    fn preview_and_apply_are_native() {
        assert_eq!(
            parse(&words(&["--preview", "p.json"])),
            Some(Call::Preview { file: "p.json" })
        );
        assert_eq!(
            parse(&words(&["--apply", "p.json"])),
            Some(Call::Apply {
                file: "p.json",
                group: None
            })
        );
        for given in [
            words(&["--apply", "p.json", "--group", "g"]),
            words(&["--group", "g", "--apply", "p.json"]),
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
            words(&[]),
            words(&["--status", "--status"]),
            words(&["--stat"]),
            words(&["--status=1"]),
            words(&["--candidate", "s:a#b"]),
            words(&["--candidate", "-s", "t"]),
            words(&["--candidate", "s:a#b", "-t"]),
            words(&["--candidate=s:a#b", "t"]),
            words(&["--preview"]),
            words(&["--preview", "-p"]),
            words(&["--preview", ""]),
            words(&["--preview", "p.json", "--group", "g"]),
            words(&["--preview=p.json"]),
            words(&["--apply"]),
            words(&["--apply", "p.json", "--group"]),
            words(&["--apply", "p.json", "--group", "-g"]),
            words(&["--apply", "p.json", "--group", "a", "--group", "b"]),
            words(&["--apply", "p.json", "--undo", "g"]),
            words(&["--appl", "p.json"]),
            words(&["--recover"]),
            words(&["--status", "--group", "x"]),
            words(&["--help"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
