use super::{related, unlinked_mentions};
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

fn mentions(notes: Vec<Note>, rel: &str) -> Vec<String> {
    let corpus = Corpus::from_notes(notes);
    unlinked_mentions(Path::new("/nowhere"), &corpus, rel)
        .unwrap_or_default()
        .iter()
        .map(|n| n.rel.clone())
        .collect()
}

#[test]
fn a_phrase_of_four_whole_words_is_a_mention_whatever_lies_between_them() {
    let subject = knowledge("k/a.md", "Retry the cache queue", "");
    let found = knowledge("k/b.md", "B", "so RETRY -- the\n cache (queue) works");
    let partial = knowledge("k/c.md", "C", "retry the cache queues");
    let short = knowledge("k/d.md", "Retry the cache", "");
    assert_eq!(
        mentions(vec![subject, found, partial.clone()], "k/a.md"),
        ["k/b.md"]
    );
    assert_eq!(
        mentions(vec![short, partial], "k/d.md"),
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
    assert_eq!(found, ["k/near.md"]);
}

#[test]
fn a_missing_year_is_looked_for_as_none() {
    let cites = knowledge("k/a.md", "A", "Smith, None.");
    let found = mentions(vec![paper("l/p.md", Value::Null), cites], "l/p.md");
    assert_eq!(found, ["k/a.md"]);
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
        assert_eq!(found, ["k/a.md"], "{text}");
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
        assert_eq!(found, Vec::<String>::new(), "{text}");
    }
}

#[test]
fn accents_and_other_scripts_match_whatever_the_case_or_the_text_around() {
    let accented = knowledge("k/a.md", "\u{c9}tude des files d'attente", "");
    let greek = knowledge(
        "k/g.md",
        "\u{39f} \u{3ba}\u{3b1}\u{3bb}\u{3cc}\u{3c2} \u{3c4}\u{3c1}\u{3cc}\u{3c0}\u{3bf}\u{3c2} \u{3b5}\u{3b4}\u{3ce}",
        "",
    );
    let cites = knowledge(
        "k/b.md",
        "B",
        "\u{4e2d} \u{130} \u{1f600} \u{e9}TUDE des FILES d'attente, \u{39f} \u{39a}\u{391}\u{39b}\u{38c}\u{3a3} \u{3a4}\u{3a1}\u{38c}\u{3a0}\u{39f}\u{3a3} \u{395}\u{394}\u{38f}; Nu\u{f1}ez (2020)",
    );
    let longer = knowledge(
        "k/c.md",
        "C",
        "Nu\u{f1}eza 2020, \u{e9}tude des files d'attentes",
    );
    let author = note(
        "literature",
        "l/p.md",
        &[
            ("title", text("Queues")),
            ("authors", Value::List(vec![text("Jos\u{e9} Nu\u{f1}ez")])),
            ("year", Value::Int("2020".into())),
        ],
        "",
    );
    for subject in [accented, greek, author] {
        let rel = subject.rel.clone();
        let found = mentions(vec![subject, cites.clone(), longer.clone()], &rel);
        assert_eq!(found, ["k/b.md"], "{rel}");
    }
}

#[test]
fn a_dotted_capital_i_matches_an_i() {
    let city = knowledge("k/a.md", "\u{130}stanbul has seven hills", "");
    let cites = knowledge("k/b.md", "B", "They say Istanbul has seven hills.");
    assert_eq!(mentions(vec![city, cites], "k/a.md"), ["k/b.md"]);
}

#[test]
fn a_link_label_is_not_a_mention_and_a_link_target_is_not_looked_for() {
    let subject = knowledge("k/a.md", "Retry the cache queue", "");
    let label = knowledge("k/b.md", "B", "[Retry the cache queue](c.md)");
    assert_eq!(
        mentions(vec![subject, label], "k/a.md"),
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
