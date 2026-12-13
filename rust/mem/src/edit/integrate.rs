//! Mirrors `memory_cli/commands/integrate.py` (`_integrate`).
//!
//! `mem [--root ROOT] synthesis integrate --candidates` is native, spelled in full and with no other word: it only
//! reads (`mem_core::notes::integrate_candidates`).
//!
//! `mem synthesis integrate FILE [--group G] [--expect-notes J]` is native for a file of `append` and `unit N` rows
//! (`mem_core::notes::integrate_rows`): the file as the one plain word, each option once, spelled in full, its value
//! in the next word and not starting with a dash. `--recover` is native (`mem_core::notes::recover_journal`), alone
//! or mixed with the other forms, which Python refuses. A `=` form, an abbreviation, `--help` and every store this
//! port reads differently go to `mem-py` unchanged, decided before the first side effect.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::notes::{
    INTEGRATE_FOLDER, IntegrateRowsRequest, integrate_candidates, integrate_rows, recover_journal,
};
use std::ffi::OsString;

/// The words of `integrate FILE [--group G] [--expect-notes J]`.
#[derive(Debug, PartialEq, Eq)]
struct RowsWords<'a> {
    file: &'a str,
    group: Option<&'a str>,
    expect_notes: Option<&'a str>,
}

/// `None` unless the words are `integrate`, one file and the two valued options, each at most once.
fn rows_words(rest: &[OsString]) -> Option<RowsWords<'_>> {
    let (verb, words) = rest.split_first()?;
    (verb == "integrate").then_some(())?;
    let mut found = RowsWords {
        file: "",
        group: None,
        expect_notes: None,
    };
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        let slot = match word {
            "--group" => &mut found.group,
            "--expect-notes" => &mut found.expect_notes,
            _ if word.starts_with('-') => return None,
            _ => {
                (found.file.is_empty() && !word.is_empty()).then_some(())?;
                found.file = word;
                continue;
            }
        };
        let value = words.next()?.to_str().filter(|v| !v.starts_with('-'))?;
        slot.replace(value).is_none().then_some(())?;
    }
    (!found.file.is_empty()).then_some(found)
}

/// Whether the words after `synthesis` are exactly `integrate --candidates`.
fn is_candidates(rest: &[OsString]) -> bool {
    matches!(rest, [verb, flag] if verb == "integrate" && flag == "--candidates")
}

/// The words of a call that carries `--recover`: the rows file (for the sandbox) and whether anything else is
/// asked, which Python refuses as a mixed call.
#[derive(Debug, PartialEq, Eq)]
struct RecoverWords<'a> {
    file: Option<&'a str>,
    mixed: bool,
}

/// `None` unless the words are `integrate` with `--recover` once, and otherwise only `--candidates` (once), one
/// file, and the two valued options (each once, spelled in full).
fn recover_words(rest: &[OsString]) -> Option<RecoverWords<'_>> {
    let (verb, words) = rest.split_first()?;
    (verb == "integrate").then_some(())?;
    let (mut recover, mut candidates, mut file) = (false, false, None);
    // a value given to `--group` or `--expect-notes`: `None` when the option is absent; an empty one is falsy in
    // Python's `(args.group or args.expect_notes) and not args.file`, so it does not make the call mixed
    let (mut group, mut expect_notes): (Option<&str>, Option<&str>) = (None, None);
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        let valued = match word {
            "--recover" => {
                (!std::mem::replace(&mut recover, true)).then_some(())?;
                continue;
            }
            "--candidates" => {
                (!std::mem::replace(&mut candidates, true)).then_some(())?;
                continue;
            }
            "--group" => &mut group,
            "--expect-notes" => &mut expect_notes,
            _ if word.starts_with('-') => return None,
            _ => {
                (file.is_none() && !word.is_empty()).then_some(())?;
                file = Some(word);
                continue;
            }
        };
        valued.is_none().then_some(())?;
        *valued = Some(words.next()?.to_str().filter(|v| !v.starts_with('-'))?);
    }
    let given = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
    recover.then_some(RecoverWords {
        file,
        mixed: candidates || given(group) || given(expect_notes) || file.is_some(),
    })
}

/// Runs `mem synthesis integrate --candidates` and returns the exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    let candidates = is_candidates(rest);
    let rows = rows_words(rest);
    let recover = recover_words(rest);
    if !candidates && rows.is_none() && recover.is_none() {
        return cli::not_mine();
    }
    let env = Env::from_process();
    let named = rows
        .as_ref()
        .map(|words| words.file)
        .or_else(|| recover.as_ref().and_then(|words| words.file));
    let file = named.map(|file| ("file", file));
    if let Err(done) = cli::sandbox_gate(&env, "synthesis", file.as_slice()) {
        return done;
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if let Some(words) = recover {
        if words.mixed {
            return Ok(cli::refuse("give a rows file or --candidates, not both"));
        }
        return cli::answer(recover_journal(Some(&root), INTEGRATE_FOLDER));
    }
    let outcome = match rows {
        Some(words) => integrate_rows(&IntegrateRowsRequest {
            env: &env,
            store: Some(&root),
            cwd: std::env::current_dir().ok().as_deref(),
            file: words.file,
            group: words.group,
            expect_notes: words.expect_notes,
            today: &config::today(&env),
            new_group: &cli::new_group,
        }),
        None => integrate_candidates(&root),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{RecoverWords, RowsWords, is_candidates, recover_words, rows_words};
    use crate::cli::argv;

    #[test]
    fn only_the_bare_listing_is_native() {
        assert!(is_candidates(&argv(&["integrate", "--candidates"])));
        for other in [
            argv(&["integrate"]),
            argv(&["integrate", "--candidate"]),
            argv(&["integrate", "--candidates=1"]),
            argv(&["integrate", "--candidates", "--group", "g"]),
            argv(&["integrate", "--candidates", "rows.txt"]),
            argv(&["integrate", "--recover"]),
            argv(&["integrate", "--help"]),
            argv(&["split", "--status"]),
        ] {
            assert!(!is_candidates(&other), "{other:?}");
        }
    }

    #[test]
    fn a_rows_file_with_its_two_options_is_native() {
        let given = argv(&["integrate", "r.txt", "--group", "g", "--expect-notes", "j"]);
        let found = rows_words(&given);
        assert_eq!(
            found,
            Some(RowsWords {
                file: "r.txt",
                group: Some("g"),
                expect_notes: Some("j")
            })
        );
        assert!(rows_words(&argv(&["integrate", "--group", "g", "r.txt"])).is_some());
        for other in [
            argv(&["integrate"]),
            argv(&["integrate", "--group", "g"]),
            argv(&["integrate", "a", "b"]),
            argv(&["integrate", "r", "--group"]),
            argv(&["integrate", "r", "--group", "--expect-notes"]),
            argv(&["integrate", "r", "--group", "a", "--group", "b"]),
            argv(&["integrate", "r", "--group=a"]),
            argv(&["integrate", "r", "--recover"]),
            argv(&["integrate", "r", "--grou", "a"]),
            argv(&["integrate", "--help"]),
            argv(&["integrate", "-"]),
            argv(&["split", "r"]),
        ] {
            assert!(rows_words(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn recover_alone_or_mixed_is_native() {
        let given = argv(&["integrate", "--recover"]);
        let alone = recover_words(&given);
        assert_eq!(
            alone,
            Some(RecoverWords {
                file: None,
                mixed: false
            })
        );
        let mixed = |words: &[&str]| recover_words(&argv(words)).map(|found| found.mixed);
        assert_eq!(mixed(&["integrate", "r.txt", "--recover"]), Some(true));
        assert_eq!(
            mixed(&["integrate", "--recover", "--candidates"]),
            Some(true)
        );
        assert_eq!(
            mixed(&["integrate", "--group", "g", "--recover"]),
            Some(true)
        );
        let full = ["integrate", "--expect-notes", "j", "--recover", "r"];
        assert_eq!(mixed(&full), Some(true));
        for other in [
            argv(&["integrate"]),
            argv(&["integrate", "r.txt"]),
            argv(&["integrate", "--recover", "--recover"]),
            argv(&["integrate", "--recover", "--recov"]),
            argv(&["integrate", "--recover=1"]),
            argv(&["integrate", "--recover", "--group"]),
            argv(&["integrate", "--recover", "--group", "-g"]),
            argv(&["integrate", "--recover", "a", "b"]),
            argv(&["integrate", "--recover", ""]),
            argv(&["split", "--recover"]),
        ] {
            assert!(recover_words(&other).is_none(), "{other:?}");
        }
    }
}
