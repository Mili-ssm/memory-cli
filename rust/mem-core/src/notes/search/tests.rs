use super::links::{blank_code_spans, file_parts, link_targets, unquote};
use super::{Corpus, split_by_cutoff};
use crate::notes::Note;
use crate::yaml::Value;
use std::collections::HashSet;

fn note(rel: &str, title: &str, body: &str) -> Note {
    Note {
        kind: "knowledge",
        rel: rel.to_owned(),
        meta: Value::Map(vec![(
            Value::Str("claim".to_owned()),
            Value::Str(title.to_owned()),
        )]),
        body: body.to_owned(),
        body_line: 1,
        text: String::new(),
        error: None,
        error_line: 0,
    }
}

fn close(left: f64, right: f64) {
    assert!(
        (left - right).abs() < 1e-12,
        "{left} is not within 1e-12 of {right}"
    );
}

#[test]
fn idf_counts_a_note_once_when_any_field_holds_the_term() {
    let corpus = Corpus::from_notes(vec![
        note("knowledge/a/x.md", "cache", "cache cache"),
        note("knowledge/a/y.md", "other", "cache"),
        note("knowledge/a/z.md", "other", "nothing"),
    ]);
    let idf = corpus.term_idf(&["cache", "absent"]);
    close(idf["cache"], (1.0_f64 + 1.5 / 2.5).ln());
    close(idf["absent"], (1.0_f64 + 3.5 / 0.5).ln());
}

#[test]
fn a_term_in_every_note_still_has_a_positive_idf() {
    let corpus = Corpus::from_notes(vec![note("knowledge/a/x.md", "cache", "cache")]);
    close(
        corpus.term_idf(&["cache"])["cache"],
        (1.0_f64 + 0.5 / 1.5).ln(),
    );
}

#[test]
fn title_and_body_weights_add_before_saturation() {
    let corpus = Corpus::from_notes(vec![note("knowledge/a/x.md", "cache", "cache x")]);
    let hits = corpus.rank("cache", 10);
    // One note: both fields sit at the average length, so the denominators are 1.
    let tf = 8.0 + 1.0;
    close(hits[0].score, (4.0_f64 / 3.0).ln() * tf * 3.0 / (tf + 2.0));
}

#[test]
fn each_field_is_length_normalized_on_its_own() {
    let corpus = Corpus::from_notes(vec![
        note("knowledge/a/short.md", "t", "cache x"),
        note("knowledge/a/long.md", "t", "cache x x x x x"),
    ]);
    let hits = corpus.rank("cache", 10);
    assert_eq!(hits[0].note.rel, "knowledge/a/short.md");
    // Body lengths 2 and 6 average 4: tf = 1 / (1 - 0.75 + 0.75 * length / 4).
    let idf = (1.0_f64 + 0.5 / 2.5).ln(); // both notes hold the term
    let score = |tf: f64| idf * tf * 3.0 / (tf + 2.0);
    close(hits[0].score, score(1.0 / (0.25 + 0.75 * 0.5)));
    close(hits[1].score, score(1.0 / (0.25 + 0.75 * 1.5)));
}

#[test]
fn ties_go_by_path_and_zero_scores_and_empty_queries_rank_nothing() {
    let corpus = Corpus::from_notes(vec![
        note("knowledge/a/b.md", "cache", "x"),
        note("knowledge/a/a.md", "cache", "x"),
        note("knowledge/a/c.md", "other", "y"),
    ]);
    let rels: Vec<_> = corpus
        .rank("cache cache", 10)
        .iter()
        .map(|h| h.note.rel.as_str())
        .collect();
    assert_eq!(rels, ["knowledge/a/a.md", "knowledge/a/b.md"]);
    assert_eq!(corpus.rank("cache", 1).len(), 1);
    assert!(corpus.rank("!!!", 10).is_empty());
    assert!(Corpus::from_notes(Vec::new()).rank("cache", 10).is_empty());
}

#[test]
fn the_cutoff_keeps_the_scores_at_half_the_top_one() {
    let corpus = Corpus::from_notes(vec![
        note("knowledge/a/a.md", "cache cache", "x"),
        note("knowledge/a/b.md", "cache", "x"),
        note("knowledge/a/c.md", "x", "cache"),
    ]);
    let ranked = corpus.rank("cache", 10);
    let (kept, hidden) = split_by_cutoff(&ranked);
    assert_eq!((kept.len(), hidden.len()), (2, 1));
    assert!(split_by_cutoff(&[]).0.is_empty());
}

#[test]
fn holders_list_the_notes_with_the_term_in_any_field() {
    let corpus = Corpus::from_notes(vec![
        note("knowledge/a/a.md", "cache", "x"),
        note("knowledge/a/b.md", "y", "cache"),
        note("knowledge/a/c.md", "y", "x"),
    ]);
    let held = corpus.holders(&["cache", "none"]);
    assert_eq!(held["cache"].len(), 2);
    assert_eq!(held["none"].len(), 0);
}

#[test]
fn code_spans_close_on_a_run_of_the_same_width_and_never_cross_a_blank_line() {
    assert_eq!(blank_code_spans("a `b` c"), "a  c");
    assert_eq!(blank_code_spans("a ``b ` c`` d"), "a  d");
    assert_eq!(blank_code_spans("a `b\nc` d"), "a \n d");
    assert_eq!(blank_code_spans("a `b\n \nc` d"), "a `b\n \nc` d");
    assert_eq!(blank_code_spans("a ``b` c"), "a ``b` c");
    assert_eq!(blank_code_spans("``` `x` ```"), "");
}

#[test]
fn targets_decode_and_normalize_like_python() {
    assert_eq!(unquote("a%20b%C3%A9%zz%4"), "a b\u{e9}%zz%4");
    assert_eq!(unquote("%FF"), "\u{fffd}");
}

#[test]
fn links_outside_code_count_with_their_reference_definitions() {
    let text = "[a](x.md#top) [b](<y z.md>) [c](https://e.org) [d](#h) [e](mailto:a@b.c) `[f](f.md)`\n\
                ```\n[g](g.md)\n```\n[h][r]\n\n[r]: ref.md \"title\"\n[i](a(b).md)";
    assert_eq!(file_parts(text), ["x.md", "y z.md", "ref.md", "a(b).md"]);
}

#[test]
fn a_folder_link_means_its_readme_and_a_path_that_leaves_the_root_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("knowledge/a")).unwrap();
    let from = note(
        "knowledge/a/n.md",
        "t",
        "[a](.) [b](..) [c](../a/x.md) [d](../../../out.md) [e](/abs.md)",
    );
    let targets = link_targets(dir.path(), &from);
    assert_eq!(
        targets.into_iter().collect::<Vec<_>>(),
        [
            "knowledge/README.md",
            "knowledge/a/README.md",
            "knowledge/a/x.md"
        ]
    );
}

#[test]
fn a_link_that_leaves_the_root_and_comes_back_names_the_note() {
    let dir = tempfile::tempdir().unwrap();
    let name = dir.path().file_name().unwrap().to_str().unwrap();
    let from = note(
        "knowledge/a/n.md",
        "t",
        &format!("[a](../../../{name}/knowledge/a/x.md)"),
    );
    let targets = link_targets(dir.path(), &from);
    assert_eq!(
        targets.into_iter().collect::<Vec<_>>(),
        ["knowledge/a/x.md"]
    );
}

#[test]
fn linked_notes_rank_by_seed_support_plus_own_score_and_skip_printed_and_excluded() {
    let dir = tempfile::tempdir().unwrap();
    let corpus = Corpus::from_notes(vec![
        note(
            "knowledge/a/top.md",
            "cache cache",
            "[h](hub.md) [o](other.md) [x](hidden.md)",
        ),
        note("knowledge/a/hub.md", "hub", "[t](top.md)"),
        note("knowledge/a/other.md", "other cache", ""),
        note("knowledge/a/hidden.md", "hidden", ""),
    ]);
    let ranked = corpus.rank("cache", 10);
    let hidden: HashSet<&str> = HashSet::from(["knowledge/a/hidden.md"]);
    let linked = corpus.linked_notes(dir.path(), &ranked, 1, &hidden);
    let rels: Vec<_> = linked.iter().map(|(n, _)| n.rel.as_str()).collect();
    // `other` matches, so its own score lifts it over `hub`, which only gets the seed's support.
    assert_eq!(rels, ["knowledge/a/other.md", "knowledge/a/hub.md"]);
    assert!(linked[0].1 > 0.0 && linked[1].1 == 0.0);
}
