//! `mem __search-rank`: a hidden, test-only entry for the differential test (`tests/parity/test_search_rank.py`).
//! It builds the note corpus under the filters given and prints, per query, the canonical JSON of what `mem-core`
//! ranks. Not in `--help`, not a supported command.
//!
//! ```text
//! mem __search-rank --root R [--type T] [--topic T] [--kind K] [--status S] [--confidence C] [--level L]
//!                   [--superseded] [--limit N] [--shown N] QUERY...
//! ```

use mem_core::files::escape_json;
use mem_core::notes::{Corpus, Filters, Hit, Stop, link_targets, split_by_cutoff};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

/// The command word of the entry.
pub(crate) const COMMAND: &str = "__search-rank";

const DEFAULT_LIMIT: usize = 10;
/// The shown count of the second link list: a fixed one, so seeds fewer than the cut-off keeps are exercised too.
const FIXED_SHOWN: usize = 3;

#[derive(Default)]
struct Args {
    root: PathBuf,
    kind_of_note: Option<String>,
    topic: Option<String>,
    kind: Option<String>,
    status: Option<String>,
    confidence: Option<String>,
    level: Option<String>,
    superseded: bool,
    limit: Option<usize>,
    queries: Vec<String>,
}

fn parse(args: &[OsString]) -> Option<Args> {
    let mut found = Args::default();
    let mut root = None;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        if !word.starts_with("--") {
            found.queries.push(word.to_owned());
            continue;
        }
        if word == "--superseded" {
            found.superseded = true;
            continue;
        }
        let value = words.next()?.to_str()?.to_owned();
        match word {
            "--root" => root = Some(PathBuf::from(value)),
            "--type" => found.kind_of_note = Some(value),
            "--topic" => found.topic = Some(value),
            "--kind" => found.kind = Some(value),
            "--status" => found.status = Some(value),
            "--confidence" => found.confidence = Some(value),
            "--level" => found.level = Some(value),
            "--limit" => found.limit = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    found.root = root?;
    Some(found)
}

fn pairs(hits: &[Hit]) -> Value {
    Value::Array(hits.iter().map(|h| json!([h.note.rel, h.score])).collect())
}

fn query_json(corpus: &Corpus, root: &std::path::Path, query: &str, limit: usize) -> Value {
    let terms = mem_core::memories::tokenize(query);
    let ranked = corpus.rank(query, limit);
    let (kept, hidden) = split_by_cutoff(&ranked);
    let hidden_rels: HashSet<&str> = hidden.iter().map(|h| h.note.rel.as_str()).collect();
    let linked = |shown: usize, exclude: &HashSet<&str>| -> Value {
        Value::Array(
            corpus
                .linked_notes(root, &ranked, shown, exclude)
                .iter()
                .map(|(note, own)| json!([note.rel, own]))
                .collect(),
        )
    };
    let holders: serde_json::Map<String, Value> = corpus
        .holders(&terms)
        .into_iter()
        .map(|(term, notes)| {
            (
                term,
                json!(notes.iter().map(|n| &n.rel).collect::<Vec<_>>()),
            )
        })
        .collect();
    json!({
        "ranked": pairs(&ranked),
        "kept": kept.len(),
        "linked": linked(kept.len(), &hidden_rels),
        "linked_fixed": linked(FIXED_SHOWN, &HashSet::new()),
        "idf": corpus.term_idf(&terms),
        "holders": holders,
    })
}

/// Per note with any link: the hub-relative paths it links to.
fn links(corpus: &Corpus, root: &std::path::Path) -> Value {
    Value::Object(
        corpus
            .notes
            .iter()
            .map(|note| (note.rel.clone(), link_targets(root, note)))
            .filter(|(_, targets)| !targets.is_empty())
            .map(|(rel, targets)| (rel, json!(targets)))
            .collect(),
    )
}

/// Runs the entry with the arguments after the command word and returns the exit code.
pub(crate) fn run(args: &[OsString]) -> i32 {
    let Some(args) = parse(args) else {
        eprintln!(
            "usage: mem __search-rank --root R [--type T] [--topic T] [--kind K] [--status S] \
[--confidence C] [--level L] [--superseded] [--limit N] QUERY..."
        );
        return 2;
    };
    let filters = Filters {
        kind_of_note: args.kind_of_note.as_deref(),
        topic: args.topic.as_deref(),
        kind: args.kind.as_deref(),
        status: args.status.as_deref(),
        confidence: args.confidence.as_deref(),
        level: args.level.as_deref(),
        superseded: args.superseded,
    };
    let (corpus, _) = match Corpus::build(&args.root, &filters) {
        Ok(built) => built,
        Err(Stop::Message(message)) => {
            println!("{}", escape_json(&json!({"error": message}).to_string()));
            return 0;
        }
        Err(Stop::Unsupported) => {
            eprintln!("mem: not supported natively");
            return 3;
        }
    };
    let limit = args.limit.unwrap_or(DEFAULT_LIMIT);
    let queries: serde_json::Map<String, Value> = args
        .queries
        .iter()
        .map(|q| (q.clone(), query_json(&corpus, &args.root, q, limit)))
        .collect();
    println!(
        "{}",
        escape_json(
            &json!({"notes": corpus.notes.len(), "queries": queries, "links": links(&corpus, &args.root)})
                .to_string()
        )
    );
    0
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    #[test]
    fn root_is_required_and_flags_take_values() {
        let words = |w: &[&str]| w.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(parse(&words(&["q"])).is_none());
        let found = parse(&words(&[
            "--root",
            "r",
            "--limit",
            "3",
            "--superseded",
            "a b",
            "c",
        ]))
        .expect("parsed");
        assert_eq!((found.limit, found.superseded), (Some(3), true));
        assert_eq!(found.queries, ["a b", "c"]);
        assert!(parse(&words(&["--root"])).is_none());
        assert!(parse(&words(&["--root", "r", "--limit", "x"])).is_none());
    }
}
