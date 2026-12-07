//! `mem __pairs-by` and `mem __due-counts`: hidden, test-only entries for the differential tests
//! (`tests/parity/test_matching.py`). Each loads the memories of the folders given and prints the canonical JSON of
//! what `mem-core` finds. Not in `--help`, not a supported command.
//!
//! ```text
//! mem __pairs-by  --today D [--floor F] [--among H]... [--budget N] [--refuted] [--scope S] DIR...
//! mem __due-counts --today D [--since D] [--budget N] [--known KEY]... [--notes ROOT] [--scope S] DIR...
//! ```

use mem_core::files::escape_json;
use mem_core::memories::{self, Budget, Memory, Options, PairSearch, Scope, Since};
use mem_core::notes;
use mem_core::py::dates::iso_date;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

/// The command word of the pair search entry.
pub(super) const PAIRS_BY: &str = "__pairs-by";
/// The command word of the due counts entry.
pub(super) const DUE_COUNTS: &str = "__due-counts";

/// The options and folders of an entry.
#[derive(Default)]
struct Args {
    today: String,
    floor: Option<f64>,
    among: Option<Vec<String>>,
    budget: Option<i64>,
    refuted: bool,
    since: Option<String>,
    known: HashSet<String>,
    notes: Option<PathBuf>,
    scope: Option<Scope>,
    folders: Vec<PathBuf>,
}

fn date(text: &str) -> Option<String> {
    iso_date(text).ok().filter(|d| d == text)
}

fn parse(args: &[OsString]) -> Option<Args> {
    let mut found = Args::default();
    let mut today = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let flag = word.to_str().filter(|w| w.starts_with("--"));
        let Some(flag) = flag else {
            found.folders.push(PathBuf::from(word));
            continue;
        };
        if flag == "--refuted" {
            found.refuted = true;
            continue;
        }
        let value = words.next()?.to_str()?;
        match flag {
            "--today" => today = Some(date(value)?),
            "--since" => found.since = Some(date(value)?),
            "--floor" => {
                found.floor = Some(value.parse().ok().filter(|f| (0.0..=1.0).contains(f))?);
            }
            "--among" => found
                .among
                .get_or_insert_with(Vec::new)
                .push(value.to_owned()),
            "--budget" => found.budget = Some(value.parse().ok()?),
            "--known" => {
                found.known.insert(value.to_owned());
            }
            "--notes" => found.notes = Some(PathBuf::from(value)),
            "--scope" => {
                found.scope = Some(match value {
                    "project" => Scope::Project,
                    "global" => Scope::Global,
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    found.today = today?;
    Some(found)
}

fn load(args: &Args) -> Vec<Memory> {
    let scope = args.scope.unwrap_or(Scope::Global);
    args.folders
        .iter()
        .flat_map(|folder| memories::load_memories(folder, scope))
        .collect()
}

fn budget_json(budget: Option<&Budget>) -> Value {
    budget.map_or(
        Value::Null,
        |b| json!({"left": b.left, "exhausted": b.exhausted}),
    )
}

fn print(value: &Value) {
    println!("{}", escape_json(&value.to_string()));
}

const USAGE: &str = "usage: mem __pairs-by --today D [--floor F] [--among H]... [--budget N] [--refuted] \
[--scope S] DIR...\n       mem __due-counts --today D [--since D] [--budget N] [--known KEY]... \
[--notes ROOT] [--scope S] [DIR...]";

/// Runs `__pairs-by` with the arguments after the command word and returns the exit code.
pub(super) fn run_pairs_by(args: &[OsString]) -> i32 {
    let Some(args) = parse(args).filter(|a| !a.folders.is_empty()) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let loaded = load(&args);
    let refs: Vec<&Memory> = loaded.iter().collect();
    let mut budget = args.budget.map(Budget::new);
    let among = args.among.as_deref();
    let found = if args.refuted {
        memories::refuted_pairs(&refs, &args.today, among, budget.as_mut())
    } else {
        memories::pairs_by(
            &refs,
            &args.today,
            PairSearch {
                among,
                budget: budget.as_mut(),
                floor: args.floor.unwrap_or(memories::STRONG),
            },
        )
    };
    let pairs: Vec<Value> = found
        .iter()
        .map(|(a, b, score)| json!([a.handle, b.handle, score]))
        .collect();
    print(&json!({"pairs": pairs, "budget": budget_json(budget.as_ref())}));
    0
}

/// Runs `__due-counts` with the arguments after the command word and returns the exit code.
pub(super) fn run_due_counts(args: &[OsString]) -> i32 {
    let Some(args) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let loaded = load(&args);
    let mut budget = args.budget.map(Budget::new);
    let Ok(found) = memories::decisions(
        &loaded,
        &args.today,
        Options {
            since: args.since.as_deref().map(Since::of_files),
            budget: budget.as_mut(),
            fill: None,
        },
    ) else {
        print(&json!({"unsupported": "a day or a write time Python's date arithmetic rejects"}));
        return 0;
    };
    let notes = args.notes.as_ref().map(|root| {
        let (retests, rereads) = notes::due_counts(root, &args.today);
        json!([retests, rereads])
    });
    print(&json!({
        "keys": found.keys(),
        "counts": found.counts(&args.known),
        "pairs_checked": found.pairs_checked,
        "budget": budget_json(budget.as_ref()),
        "notes": notes,
    }));
    0
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn args(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn today_is_required_and_flags_take_values() {
        assert!(parse(&args(&["a"])).is_none());
        let found = parse(&args(&[
            "--today",
            "2026-12-05",
            "--among",
            "x",
            "--among",
            "y",
            "--budget",
            "7",
            "d",
        ]))
        .expect("parsed");
        assert_eq!(found.among, Some(vec!["x".to_owned(), "y".to_owned()]));
        assert_eq!((found.budget, found.folders.len()), (Some(7), 1));
        assert!(parse(&args(&["--today", "2026-13-05"])).is_none());
        assert!(parse(&args(&["--today", "2026-12-05", "--floor", "1.5"])).is_none());
        assert!(parse(&args(&["--today", "2026-12-05", "--budget"])).is_none());
    }
}
