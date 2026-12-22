use super::{Args, author_slug, instruction_word, plan, repeats_author};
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
    assert_eq!(instruction_word("so-use-it"), Some("use"));
    assert_eq!(instruction_word("limits-so"), None);
    assert!(repeats_author("ethereum-org-x", "ethereumorg"));
    assert!(!repeats_author("hopper", "gracehopper"));
    assert_eq!(author_slug("O'Neil Jr."), "oneiljr");
    assert_eq!(author_slug("Zoë Ünal-Łuk"), "zoeunaluk");
}

#[test]
fn a_linked_note_keeps_its_link_and_stamp_last() {
    let mut fields = knowledge("limits", "queue");
    fields.push(("part_of", "queues#basics".to_owned()));
    fields.push(("part_of_hash", "u:0123456789".to_owned()));
    let made = planned(&fields).expect("planned");
    let head = made.text.split("\n---\n").next().expect("head");
    let tail: Vec<&str> = head.lines().rev().take(3).collect();
    assert_eq!(
        tail[..2],
        ["part_of_hash: u:0123456789", "part_of: queues#basics"]
    );
    assert!(tail[2].starts_with("updated:"), "{tail:?}");
}
