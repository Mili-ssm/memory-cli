use super::{Args, plan, reads_as_instruction, repeats_author, slugify};
use crate::notes::topics::Topics;

const TOPICS: &str = "cache: {}\nqueue: {parent: cache}\n";

fn known() -> Topics {
    Topics::from_text(TOPICS).expect("topics")
}

fn knowledge(slug: &str, topics: &str) -> Vec<(&'static str, String)> {
    vec![
        ("slug", slug.to_owned()),
        ("claim", "A claim".to_owned()),
        ("topics", topics.to_owned()),
        ("confidence", "high".to_owned()),
        ("level", "basic".to_owned()),
        ("origin", "research".to_owned()),
    ]
}

fn planned(fields: &[(&'static str, String)]) -> Result<super::Plan, super::Refused> {
    let borrowed: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    plan(
        "knowledge",
        &Args(&borrowed),
        &known(),
        "\n## Claim\n",
        "2026-12-06",
    )
}

#[test]
fn a_knowledge_note_lists_its_topics_with_their_ancestors_in_the_domain_folder() {
    let made = planned(&knowledge("limits-hold", "queue")).expect("planned");
    assert_eq!(made.rel, "knowledge/cache/limits-hold.md");
    assert!(
        made.text
            .starts_with("---\nclaim: A claim\ntopics: [queue, cache]\n")
    );
    assert!(
        made.text
            .ends_with("updated: '2026-12-06'\n---\n\n## Claim\n")
    );
}

#[test]
fn what_python_refuses_is_refused_here_too() {
    for (slug, topics) in [
        ("use-limits", "cache"),
        ("Limits", "cache"),
        ("limits", "nowhere"),
        ("limits", " , "),
    ] {
        assert!(
            planned(&knowledge(slug, topics)).is_err(),
            "{slug} {topics}"
        );
    }
}

#[test]
fn the_name_rules() {
    assert!(reads_as_instruction("so-use-it"));
    assert!(!reads_as_instruction("limits-so"));
    assert!(repeats_author("ethereum-org-x", "ethereumorg"));
    assert!(!repeats_author("hopper", "gracehopper"));
    assert_eq!(slugify("O'Neil Jr."), "oneiljr");
}
