use super::{Covering, Options, Stop, TEMPLATE, checked_topics, plan};
use crate::notes::topics::Topics;

fn known() -> Topics {
    Topics::from_text("cache: {}\nqueue: {parent: cache}\nnet: {}\n").expect("topics")
}

fn options<'a>(title: &'a str, slug: &'a str) -> Options<'a> {
    Options {
        title,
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
    let listed = checked_topics(" queue, net ,", &known(), &[]).expect("topics");
    let made = plan(&options("Alpha: beta", "alpha"), &listed).expect("planned");
    assert_eq!(made.rel, "syntheses/alpha.md");
    assert_eq!(made.slug, "alpha");
    assert_eq!(
        made.text,
        "---\ntitle: 'Alpha: beta'\ntopics: [queue, net]\ncreated: '2026-12-06'\nupdated: '2026-12-06'\n---\n\n## Summary\n\n\n"
    );
}

#[test]
fn a_title_with_the_summary_slot_loses_it_as_in_python() {
    let made = plan(&options("x {summary} y", "a"), &["net"]).expect("planned");
    assert!(made.text.starts_with("---\ntitle: x  y\n"), "{}", made.text);
}

#[test]
fn the_topics_python_refuses_are_refused_in_its_words() {
    let other = [Covering {
        handle: "caches".to_owned(),
        topics: vec!["cache".to_owned()],
    }];
    for (topics, covered, message) in [
        (" , ", &[][..], "at least one topic is required"),
        (
            "net,nowhere",
            &[][..],
            "unknown topic 'nowhere': use an id from topics.yaml or add it there",
        ),
        (
            "net,cache",
            &other[..],
            "s:caches already covers the topic cache; add a part to it.",
        ),
    ] {
        assert_eq!(
            checked_topics(topics, &known(), covered),
            Err(message.to_owned()),
            "{topics:?}"
        );
    }
}

#[test]
fn a_slug_that_is_not_a_handle_is_refused_in_pythons_words() {
    for slug in ["A", "a--b", "-a", "", "a.b"] {
        assert_eq!(
            plan(&options("T", slug), &["net"]),
            Err(Stop::Refused(format!(
                "invalid slug {}: use lowercase letters, digits and hyphens",
                crate::py::repr::repr(slug)
            ))),
            "{slug:?}"
        );
    }
}

#[test]
fn a_control_character_in_the_title_is_not_judged() {
    assert!(matches!(
        plan(&options("a\nb", "a"), &["net"]),
        Err(Stop::Unjudged(_))
    ));
}

#[test]
fn a_summary_is_cleaned_of_line_ends_at_both_ends_and_placed_in_the_template() {
    let made = plan(
        &Options {
            summary: "\n\nFirst line.\nSecond.\n\n",
            ..options("Alpha", "alpha")
        },
        &["net"],
    )
    .expect("planned");
    assert!(
        made.text.ends_with("## Summary\n\nFirst line.\nSecond.\n"),
        "{}",
        made.text
    );
}
