use super::{Row, Tally, docs_path, link_targets, rows};

fn row(line: usize, query: &str, wanted: &[&str]) -> Row {
    Row {
        line,
        query: query.to_owned(),
        wanted: wanted.iter().map(|w| (*w).to_owned()).collect(),
    }
}

#[test]
fn only_the_query_table_is_read() {
    let text = "| Cause | Meaning |\n| --- | --- |\n| x | [a](a.md) |\n\n\
                | Query | Expected notes |\n| --- | --- |\n| `a b` | [k](../knowledge/k.md#top) |\n| : - | [z](z.md) |\n\
                | three | cells | here |\n|  | [e](e.md) |\n";
    assert_eq!(
        rows(text, false),
        Some(vec![row(7, "a b", &["knowledge/k.md"])])
    );
}

#[test]
fn a_row_may_expect_several_notes_or_none() {
    let text = "| Query | Expected notes |\n| zz | [a](a.md), [b](sub/../b.md) |\n| yy | none |\n";
    assert_eq!(
        rows(text, false),
        Some(vec![
            row(2, "zz", &["docs/a.md", "docs/b.md"]),
            row(3, "yy", &[])
        ])
    );
}

#[test]
fn links_are_read_as_the_pattern_reads_them() {
    assert_eq!(
        link_targets("[a](x.md) [b] (y.md) [c](d e.md) [f](g.md)"),
        ["x.md", "g.md"]
    );
    assert_eq!(link_targets("[[a](x.md)"), ["x.md"]);
    assert_eq!(link_targets("[a]()"), Vec::<&str>::new());
}

#[test]
fn a_link_path_is_normalized_under_docs() {
    assert_eq!(docs_path("../a//b/./c.md#x"), "a/b/c.md");
    assert_eq!(docs_path("../../../a.md"), "../../a.md");
    assert_eq!(docs_path(".."), ".");
}

#[test]
fn a_windows_backslash_is_left_to_python() {
    assert_eq!(rows("| Query | E |\n| a | [x](a\\b.md) |\n", true), None);
    assert!(rows("| Query | E |\n| a | [x](a\\b.md) |\n", false).is_some());
}

fn tally(found: usize, expected: usize, reciprocal: f64) -> Tally {
    Tally {
        misses: vec!["m".to_owned()],
        found,
        expected,
        reciprocal,
    }
}

#[test]
fn the_figures_are_formatted_as_python_formats_them() {
    // 1/8 and 1/16 are ties that Python rounds to even
    let report = tally(1, 8, 0.5).report(Some(0.0));
    assert_eq!(report.stdout, "m\nrecall@10: 0.12 (1/8)\nMRR@10: 0.062\n");
}

#[test]
fn a_breach_of_either_trigger_exits_1_with_a_note() {
    let note = "search-eval: below the revisit trigger (recall@10 0.80, MRR@10 0.600): see C-6 in docs/requirements.md\n";
    assert_eq!(tally(5, 5, 2.0).report(None).stderr, note);
    assert_eq!(tally(4, 5, 4.0).report(None).code, 0);
    assert_eq!(tally(5, 5, 3.0).report(None).code, 0);
    assert_eq!(tally(5, 5, 2.9).report(None).code, 1);
    assert_eq!(tally(3, 5, 3.0).report(None).code, 1);
}

#[test]
fn min_replaces_the_triggers() {
    let report = tally(1, 2, 0.5).report(Some(0.5));
    assert_eq!((report.code, report.stderr.as_str()), (0, ""));
    assert_eq!(tally(1, 2, 0.5).report(Some(0.51)).code, 1);
    assert_eq!(tally(1, 2, 0.5).report(Some(0.51)).stderr, "");
}

#[test]
fn an_empty_table_measures_one() {
    let report = Tally {
        misses: Vec::new(),
        found: 0,
        expected: 0,
        reciprocal: 0.0,
    }
    .report(None);
    assert_eq!(report.stdout, "recall@10: 1.00 (0/0)\nMRR@10: 1.000\n");
    assert_eq!(report.code, 0);
}
