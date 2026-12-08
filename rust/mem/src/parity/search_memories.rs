//! `mem __search-memories`: a hidden, test-only entry for the differential test (`tests/parity/test_search_memories.py`).
//! It loads the lists a search sees from the working folder and prints the canonical JSON of the hits for each
//! query. Not in `--help`, not a supported command.
//!
//! ```text
//! mem __search-memories --today D [--cap N] [--all-memories] [--children] [--root DIR] [--exclude PATH]... --query Q...
//! ```

use mem_core::config::Env;
use mem_core::files::escape_json;
use mem_core::memories::search::{Request, Shown, load};
use mem_core::memories::tokenize;
use mem_core::py::dates::iso_date;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Instant;

/// The command word of the entry.
pub(super) const COMMAND: &str = "__search-memories";

const USAGE: &str = "usage: mem __search-memories --today D [--cap N] [--all-memories] [--children] \
[--root DIR] [--exclude PATH]... --query Q...";

struct Args {
    today: String,
    cap: usize,
    all_memories: bool,
    children: bool,
    root: Option<PathBuf>,
    exclude: HashSet<PathBuf>,
    queries: Vec<String>,
}

fn parse(args: &[OsString]) -> Option<Args> {
    let mut found = Args {
        today: String::new(),
        cap: 3,
        all_memories: false,
        children: false,
        root: None,
        exclude: HashSet::new(),
        queries: Vec::new(),
    };
    let mut today = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--all-memories" => found.all_memories = true,
            "--children" => found.children = true,
            "--today" => {
                let value = words.next()?.to_str()?;
                today = Some(iso_date(value).ok().filter(|d| d == value)?);
            }
            "--cap" => found.cap = words.next()?.to_str()?.parse().ok()?,
            "--root" => found.root = Some(PathBuf::from(words.next()?)),
            "--exclude" => {
                found.exclude.insert(PathBuf::from(words.next()?));
            }
            "--query" => found.queries.push(words.next()?.to_str()?.to_owned()),
            _ => return None,
        }
    }
    found.today = today?;
    Some(found)
}

/// Runs `__search-memories` with the arguments after the command word and returns the exit code.
pub(super) fn run(args: &[OsString]) -> i32 {
    let Some(args) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let env = Env::from_process();
    let cwd = std::env::current_dir().ok();
    let store = args.root.as_deref().filter(|r| r.is_dir());
    let request = Request {
        cwd: cwd.as_deref(),
        env: &env,
        store,
        children: args.children,
        exclude: &args.exclude,
        clock: Instant::now,
    };
    let output = match load(&request) {
        Err(why) => json!({"unsupported": why.0}),
        Ok(loaded) => {
            let shown = Shown {
                cap: args.cap,
                all_memories: args.all_memories,
            };
            let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
            let queries: Vec<Value> = args
                .queries
                .iter()
                .map(|query| {
                    let scopes = loaded.hits(&tokenize(query), &args.today, shown, (&env, store));
                    let forgotten: usize = scopes.iter().map(|s| s.forgotten).sum();
                    let scopes: Vec<Value> = scopes
                        .iter()
                        .map(|s| {
                            let hits: Vec<&str> = s.hits.iter().map(|m| m.handle.as_str()).collect();
                            json!({"label": s.label, "hits": hits, "more": s.more, "forgotten": s.forgotten})
                        })
                        .collect();
                    json!({"query": query, "scopes": scopes, "forgotten": forgotten})
                })
                .collect();
            json!({
                "unsupported": null,
                "scopes": loaded.scopes.iter().map(|s| json!([s.label, s.memories.len()])).collect::<Vec<_>>(),
                "skipped": loaded.skipped.iter().map(|(p, _)| name(p)).collect::<Vec<_>>(),
                "dropped": loaded.dropped,
                "queries": queries,
            })
        }
    };
    println!("{}", escape_json(&output.to_string()));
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
        assert!(parse(&args(&["--query", "a"])).is_none());
        let found = parse(&args(&[
            "--today",
            "2026-12-05",
            "--cap",
            "2",
            "--all-memories",
            "--query",
            "a b",
            "--query",
            "c",
        ]))
        .expect("parsed");
        assert_eq!(
            (found.cap, found.all_memories, found.queries.len()),
            (2, true, 2)
        );
        assert!(parse(&args(&["--today", "2026-13-05"])).is_none());
        assert!(parse(&args(&["--today", "2026-12-05", "--cap"])).is_none());
    }
}
