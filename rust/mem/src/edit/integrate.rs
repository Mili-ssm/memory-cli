//! Mirrors `memory_cli/commands/integrate.py` (`_integrate`).
//!
//! `mem [--root ROOT] synthesis integrate --candidates` is native, spelled in full and with no other word: it only
//! reads (`mem_core::notes::integrate_candidates`).
//!
//! `mem synthesis integrate FILE [--group G] [--expect-notes J]` is native for a file of `append` rows
//! (`mem_core::notes::integrate_rows`): the file as the one plain word, each option once, spelled in full, its value
//! in the next word and not starting with a dash. `--recover`, a `=` form, an abbreviation, `--help`, a `unit N`
//! row and every store this port reads differently go to `mem-py` unchanged, decided before the first side effect.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::Outcome;
use mem_core::notes::{IntegrateRowsRequest, integrate_candidates, integrate_rows};
use std::ffi::OsString;
use std::fmt::Write;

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

/// 32 lowercase hexadecimal digits from the system's randomness (`uuid.uuid4().hex`).
fn new_group() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    }))
}

/// Whether the words after `synthesis` are exactly `integrate --candidates`.
fn is_candidates(rest: &[OsString]) -> bool {
    matches!(rest, [verb, flag] if verb == "integrate" && flag == "--candidates")
}

/// Runs `mem synthesis integrate --candidates` and returns the exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    let candidates = is_candidates(rest);
    let rows = rows_words(rest);
    if !candidates && rows.is_none() {
        return None;
    }
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !files::is_dir(&root) {
        return None;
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
            new_group: &new_group,
        }),
        None => integrate_candidates(&root),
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
    use super::{RowsWords, is_candidates, rows_words};
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_bare_listing_is_native() {
        assert!(is_candidates(&words(&["integrate", "--candidates"])));
        for other in [
            words(&["integrate"]),
            words(&["integrate", "--candidate"]),
            words(&["integrate", "--candidates=1"]),
            words(&["integrate", "--candidates", "--group", "g"]),
            words(&["integrate", "--candidates", "rows.txt"]),
            words(&["integrate", "--recover"]),
            words(&["integrate", "--help"]),
            words(&["split", "--status"]),
        ] {
            assert!(!is_candidates(&other), "{other:?}");
        }
    }

    #[test]
    fn a_rows_file_with_its_two_options_is_native() {
        let given = words(&["integrate", "r.txt", "--group", "g", "--expect-notes", "j"]);
        let found = rows_words(&given);
        assert_eq!(
            found,
            Some(RowsWords {
                file: "r.txt",
                group: Some("g"),
                expect_notes: Some("j")
            })
        );
        assert!(rows_words(&words(&["integrate", "--group", "g", "r.txt"])).is_some());
        for other in [
            words(&["integrate"]),
            words(&["integrate", "--group", "g"]),
            words(&["integrate", "a", "b"]),
            words(&["integrate", "r", "--group"]),
            words(&["integrate", "r", "--group", "--expect-notes"]),
            words(&["integrate", "r", "--group", "a", "--group", "b"]),
            words(&["integrate", "r", "--group=a"]),
            words(&["integrate", "r", "--recover"]),
            words(&["integrate", "r", "--grou", "a"]),
            words(&["integrate", "--help"]),
            words(&["integrate", "-"]),
            words(&["split", "r"]),
        ] {
            assert!(rows_words(&other).is_none(), "{other:?}");
        }
    }
}
