//! The field rules of a note's frontmatter: the per-field validators and the type schemas (`notes/fields.py`).

use crate::notes::meta::get;
use crate::py;
use crate::yaml::Value;
use regex::Regex;
use std::sync::LazyLock;

/// Noun/verb homographs are left out on purpose (`_IMPERATIVES`).
const IMPERATIVES: [&str; 33] = [
    "add", "always", "apply", "ask", "avoid", "choose", "compare", "consider", "curate", "define",
    "do", "dont", "ensure", "fix", "give", "include", "isolate", "keep", "make", "never", "prefer",
    "put", "remove", "replace", "require", "show", "tell", "treat", "try", "use", "validate",
    "verify", "wrap",
];

/// The imperative that makes a knowledge file stem read as an instruction: the first token and the token right
/// after a `so` or `then` token (`instruction_word`).
pub(super) fn instruction_word(stem: &str) -> Option<&str> {
    let tokens: Vec<&str> = stem.split('-').collect();
    let mut positions = vec![0];
    positions.extend(
        tokens[..tokens.len() - 1]
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(**t, "so" | "then"))
            .map(|(i, _)| i + 1),
    );
    positions
        .into_iter()
        .map(|i| tokens[i])
        .find(|t| IMPERATIVES.contains(t))
}

const LEVELS: &[&str] = &[
    "basic",
    "beginner",
    "intermediate",
    "advanced",
    "expert",
    "niche",
];

/// How a field's value is judged.
#[derive(Clone, Copy)]
pub(super) enum Rule {
    Text,
    OneOf(&'static [&'static str]),
    Year,
    Url,
    Date,
    Month,
    Authors,
    Topics,
    PartOf,
    PartHash,
    Handle,
    Handles,
    Disputed,
}

/// Fields a note may omit (`OPTIONAL_FIELDS`).
pub(super) const OPTIONAL: [&str; 5] = [
    "part_of",
    "part_of_hash",
    "superseded_by",
    "distinct_from",
    "disputed",
];

/// The schema of a note type in the order of the spec tables (`SCHEMAS`).
pub(super) fn schema(kind: &str) -> &'static [(&'static str, Rule)] {
    match kind {
        "literature" => &[
            ("title", Rule::Text),
            ("authors", Rule::Authors),
            ("year", Rule::Year),
            (
                "kind",
                Rule::OneOf(&["paper", "book", "article", "web", "talk", "repo", "dataset"]),
            ),
            ("level", Rule::OneOf(LEVELS)),
            ("url", Rule::Url),
            ("topics", Rule::Topics),
            ("added", Rule::Date),
            ("superseded_by", Rule::Handle),
            ("distinct_from", Rule::Handles),
        ],
        "knowledge" => &[
            ("claim", Rule::Text),
            ("topics", Rule::Topics),
            ("confidence", Rule::OneOf(&["high", "medium", "low"])),
            ("level", Rule::OneOf(LEVELS)),
            (
                "origin",
                Rule::OneOf(&["literature", "research", "experience"]),
            ),
            ("updated", Rule::Date),
            ("part_of", Rule::PartOf),
            ("part_of_hash", Rule::PartHash),
            ("superseded_by", Rule::Handle),
            ("distinct_from", Rule::Handles),
            ("disputed", Rule::Disputed),
        ],
        _ => &[
            ("title", Rule::Text),
            ("question", Rule::Text),
            (
                "status",
                Rule::OneOf(&["idea", "active", "paused", "done", "abandoned"]),
            ),
            ("started", Rule::Month),
            ("topics", Rule::Topics),
            ("superseded_by", Rule::Handle),
            ("distinct_from", Rule::Handles),
        ],
    }
}

static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[0-9]{4}-[0-9]{2}-[0-9]{2}\z").expect("a valid pattern"));
static MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[0-9]{4}-(0[1-9]|1[0-2])\z").expect("a valid pattern"));
static PART_OF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[a-z0-9]+(?:-[a-z0-9]+)*#[a-z0-9]+(?:-[a-z0-9]+)*\z").expect("a valid pattern")
});
static PART_HASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A(?:u:)?[0-9a-f]{10}\z").expect("a valid pattern"));

/// `part_of` is `<synthesis handle>#<section handle>`.
pub(super) fn is_part_of(text: &str) -> bool {
    PART_OF.is_match(text)
}

fn text_of(value: &Value) -> Option<&str> {
    match value {
        Value::Str(text) => Some(text),
        _ => None,
    }
}

fn filled(value: &Value) -> bool {
    text_of(value).is_some_and(|t| !py::strip(t).is_empty())
}

/// A real calendar date written `YYYY-MM-DD` (`date.fromisoformat` after the shape check).
fn real_date(text: &str) -> bool {
    if !DATE.is_match(text) {
        return false;
    }
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let longest = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => 0,
    };
    year >= 1 && day >= 1 && day <= longest
}

fn is_date(value: &Value) -> bool {
    text_of(value).is_some_and(real_date)
}

fn is_url(value: &Value) -> bool {
    text_of(value).is_some_and(|t| t.starts_with("http://") || t.starts_with("https://"))
}

/// Whether `value` is a valid `authors` list (`_authors(v) is None`).
pub(in crate::notes) fn authors_ok(value: &Value) -> bool {
    matches!(value, Value::List(items) if !items.is_empty() && items.iter().all(filled))
}

pub(in crate::notes) fn disputed_ok(value: &Value) -> bool {
    const KEYS: [&str; 4] = ["date", "fact", "source", "quote"];
    let Value::List(entries) = value else {
        return false;
    };
    !entries.is_empty()
        && entries.iter().all(|entry| {
            let Value::Map(pairs) = entry else {
                return false;
            };
            let named = pairs.len() == KEYS.len()
                && KEYS.iter().all(|k| {
                    pairs
                        .iter()
                        .any(|(key, _)| matches!(key, Value::Str(s) if s == k))
                });
            named
                && get(entry, "date").is_some_and(is_date)
                && ["fact", "source", "quote"]
                    .iter()
                    .all(|k| get(entry, k).is_some_and(filled))
                && get(entry, "source").is_some_and(is_url)
        })
}

/// What to do about an invalid value, `None` when it is valid (`SCHEMAS[...]` validators).
pub(super) fn fix(rule: Rule, value: &Value) -> Option<String> {
    let (ok, hint) = match rule {
        Rule::Text => (filled(value), "set a non-empty string".to_owned()),
        Rule::OneOf(allowed) => (
            text_of(value).is_some_and(|t| allowed.contains(&t)),
            format!("use one of {}", allowed.join(", ")),
        ),
        Rule::Year => (
            matches!(value, Value::Int(_)),
            "set an integer year".to_owned(),
        ),
        Rule::Url => (
            is_url(value),
            "start the url with http:// or https://".to_owned(),
        ),
        Rule::Date => (
            is_date(value),
            "use a real date as a YYYY-MM-DD string".to_owned(),
        ),
        Rule::Month => (
            text_of(value).is_some_and(|t| MONTH.is_match(t)),
            "use a \"YYYY-MM\" string".to_owned(),
        ),
        Rule::Authors => (
            authors_ok(value),
            "set a list of one or more non-empty strings".to_owned(),
        ),
        Rule::Topics => (
            matches!(value, Value::List(items) if items.iter().all(|t| matches!(t, Value::Str(_)))),
            "set a list of topic ids from topics.yaml".to_owned(),
        ),
        Rule::PartOf => (
            text_of(value).is_some_and(is_part_of),
            "use <synthesis handle>#<section handle>".to_owned(),
        ),
        Rule::PartHash => (
            text_of(value).is_some_and(|t| PART_HASH.is_match(t)),
            "set the 10-hex fingerprint of the section (`u:` first for a per-note one)".to_owned(),
        ),
        Rule::Handle => (filled(value), "use the handle of a note".to_owned()),
        Rule::Handles => (
            matches!(value, Value::List(items) if items.iter().all(filled)),
            "set a list of note handles".to_owned(),
        ),
        Rule::Disputed => (
            disputed_ok(value),
            "set a non-empty list of {date, fact, source, quote} entries (mem note dispute writes them)"
                .to_owned(),
        ),
    };
    (!ok).then_some(hint)
}

#[cfg(test)]
mod tests {
    use super::{instruction_word, real_date};

    #[test]
    fn dates_are_real_calendar_days() {
        assert!(real_date("2024-02-29"));
        assert!(!real_date("2023-02-29"));
        assert!(!real_date("2023-13-01"));
        assert!(!real_date("0000-01-01"));
        assert!(!real_date("2023-1-01"));
    }

    #[test]
    fn an_instruction_is_the_first_token_or_the_one_after_so_or_then() {
        assert_eq!(instruction_word("use-it"), Some("use"));
        assert_eq!(instruction_word("x-so-keep-it"), Some("keep"));
        assert_eq!(instruction_word("x-then"), None);
        assert_eq!(instruction_word("cache-is-fast"), None);
    }
}
