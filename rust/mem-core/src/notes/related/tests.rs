use super::{MentionUnsupported, related, unlinked_mentions};
use crate::notes::Note;
use crate::notes::search::Corpus;
use crate::yaml::Value;
use std::path::Path;

fn note(kind: &'static str, rel: &str, pairs: &[(&str, Value)], body: &str) -> Note {
    Note {
        kind,
        rel: rel.to_owned(),
        meta: Value::Map(
            pairs
                .iter()
                .map(|(k, v)| (Value::Str((*k).to_owned()), v.clone()))
                .collect(),
        ),
        body: body.to_owned(),
        body_line: 1,
        text: String::new(),
        error: None,
        error_line: 0,
    }
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn knowledge(rel: &str, claim: &str, body: &str) -> Note {
    note("knowledge", rel, &[("claim", text(claim))], body)
}

fn paper(rel: &str, year: Value) -> Note {
    note(
        "literature",
        rel,
        &[
            ("title", text("Queue theory")),
            ("authors", Value::List(vec![text("Ada Smith")])),
            ("year", year),
        ],
        "",
    )
}

fn mentions(notes: Vec<Note>, rel: &str) -> Result<Vec<String>, MentionUnsupported> {
    let corpus = Corpus::from_notes(notes);
    unlinked_mentions(Path::new("/nowhere"), &corpus, rel).map(|found| {
        found
            .unwrap_or_default()
            .iter()
            .map(|n| n.rel.clone())
            .collect()
    })
}

#[test]
fn a_phrase_of_four_whole_words_is_a_mention_whatever_lies_between_them() {
    let subject = knowledge("k/a.md", "Retry the cache queue", "");
    let found = knowledge("k/b.md", "B", "so RETRY -- the\n cache (queue) works");
    let partial = knowledge("k/c.md", "C", "retry the cache queues");
    let short = knowledge("k/d.md", "Retry the cache", "");
    assert_eq!(
        mentions(vec![subject, found, partial.clone()], "k/a.md").unwrap(),
        ["k/b.md"]
    );
    assert_eq!(
        mentions(vec![short, partial], "k/d.md").unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_surname_and_a_year_within_forty_characters_are_a_mention() {
    let near = knowledge("k/near.md", "N", &format!("Smith {} 2020", "x".repeat(38)));
    let far = knowledge("k/far.md", "F", &format!("Smith {} 2020", "x".repeat(39)));
    let word = knowledge("k/word.md", "W", "Smithy 2020 and Smith 20201");
    let found = mentions(
        vec![paper("l/p.md", Value::Int("2020".into())), near, far, word],
        "l/p.md",
    );
    assert_eq!(found.unwrap(), ["k/near.md"]);
}

#[test]
fn a_missing_year_is_looked_for_as_none() {
    let cites = knowledge("k/a.md", "A", "Smith, None.");
    let found = mentions(vec![paper("l/p.md", Value::Null), cites], "l/p.md");
    assert_eq!(found.unwrap(), ["k/a.md"]);
}

#[test]
fn a_float_year_is_looked_for_as_python_writes_it() {
    for (year, text) in [
        (2020.0, "Smith 2020.0"),
        (-1.5, "Smith x-1.5"),
        (1e22, "Smith 1e+22"),
    ] {
        let cites = knowledge("k/a.md", "A", text);
        let found = mentions(vec![paper("l/p.md", Value::Float(year)), cites], "l/p.md");
        assert_eq!(found.unwrap(), ["k/a.md"], "{text}");
    }
}

#[test]
fn a_float_year_is_not_looked_for_as_another_number() {
    // Python's regex finds none of these: `2020.0` is not `2020`, `-1.5` needs a word character before the
    // sign, and `1e+22` is not written out in digits.
    for (year, text) in [
        (2020.0, "Smith 2020"),
        (-1.5, "Smith 1.5"),
        (-1.5, "Smith -1.5"),
        (1e22, "Smith 10000000000000000000000"),
    ] {
        let cites = knowledge("k/a.md", "A", text);
        let found = mentions(vec![paper("l/p.md", Value::Float(year)), cites], "l/p.md");
        assert_eq!(found.unwrap(), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn text_outside_the_reproduced_ranges_is_left_to_python() {
    let subject = knowledge("k/a.md", "Retry the cache queue", "");
    let accented = knowledge("k/b.md", "B", "na\u{ef}ve");
    assert_eq!(
        mentions(vec![subject, accented], "k/a.md"),
        Err(MentionUnsupported)
    );
}

#[test]
fn a_link_label_is_not_a_mention_and_a_link_target_is_not_looked_for() {
    let subject = knowledge("k/a.md", "Retry the cache queue", "");
    let label = knowledge("k/b.md", "B", "[Retry the cache queue](c.md)");
    assert_eq!(
        mentions(vec![subject, label], "k/a.md").unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn related_lists_links_backlinks_and_similar_notes_apart() {
    let notes = vec![
        knowledge("k/a.md", "cache queue", "[b](b.md)"),
        knowledge("k/b.md", "other", ""),
        knowledge("k/c.md", "cache", "[a](a.md)"),
        knowledge("k/d.md", "cache queue shard", ""),
    ];
    let corpus = Corpus::from_notes(notes);
    let found = related(Path::new("/nowhere"), &corpus, "k/a.md", 5).unwrap();
    let rels = |list: &[&Note]| list.iter().map(|n| n.rel.clone()).collect::<Vec<_>>();
    assert_eq!(rels(&found.links_to), ["k/b.md"]);
    assert_eq!(rels(&found.linked_from), ["k/c.md"]);
    assert_eq!(rels(&found.similar), ["k/d.md"]);
    assert!(related(Path::new("/nowhere"), &corpus, "k/zzz.md", 5).is_none());
}
