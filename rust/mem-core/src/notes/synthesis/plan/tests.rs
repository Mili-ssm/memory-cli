use super::{Options, TEMPLATE, plan};
use crate::notes::topics::Topics;

fn known() -> Topics {
    Topics::from_text("cache: {}\nqueue: {parent: cache}\nnet: {}\n").expect("topics")
}

fn options<'a>(title: &'a str, topics: &'a str, slug: &'a str) -> Options<'a> {
    Options {
        title,
        topics,
        slug,
        summary: "",
        today: "2026-12-06",
    }
}

#[test]
fn the_template_is_the_one_python_reads() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../memory_cli/templates/synthesis.md");
    assert_eq!(
        std::fs::read_to_string(file).expect("the template"),
        TEMPLATE
    );
}

#[test]
fn a_synthesis_has_its_topics_as_listed_and_an_empty_summary() {
    let made = plan(
        &options("Alpha: beta", " queue, net ,", "alpha"),
        &known(),
        &[],
    )
    .expect("planned");
    assert_eq!(made.rel, "syntheses/alpha.md");
    assert_eq!(made.slug, "alpha");
    assert_eq!(
        made.text,
        "---\ntitle: 'Alpha: beta'\ntopics: [queue, net]\ncreated: '2026-12-06'\nupdated: '2026-12-06'\n---\n\n## Summary\n\n\n"
    );
}

#[test]
fn a_title_with_the_summary_slot_loses_it_as_in_python() {
    let made = plan(&options("x {summary} y", "net", "a"), &known(), &[]).expect("planned");
    assert!(made.text.starts_with("---\ntitle: x  y\n"), "{}", made.text);
}

#[test]
fn what_python_refuses_is_refused_here_too() {
    let other = [vec!["cache".to_owned()]];
    for (topics, slug, covered) in [
        (" , ", "a", &[][..]),
        ("nowhere", "a", &[][..]),
        ("net,cache", "a", &other[..]),
        ("net", "A", &[][..]),
        ("net", "a--b", &[][..]),
        ("net", "-a", &[][..]),
        ("net", "", &[][..]),
        ("net", "a.b", &[][..]),
    ] {
        assert!(
            plan(&options("T", topics, slug), &known(), covered).is_err(),
            "{topics:?} {slug:?}"
        );
    }
    assert!(plan(&options("a\nb", "net", "a"), &known(), &[]).is_err());
}

#[test]
fn a_summary_is_cleaned_of_line_ends_at_both_ends_and_placed_in_the_template() {
    let made = plan(
        &Options {
            summary: "\n\nFirst line.\nSecond.\n\n",
            ..options("Alpha", "net", "alpha")
        },
        &known(),
        &[],
    )
    .expect("planned");
    assert!(
        made.text.ends_with("## Summary\n\nFirst line.\nSecond.\n"),
        "{}",
        made.text
    );
}
