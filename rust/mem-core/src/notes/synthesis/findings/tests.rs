use super::{section_messages, summary_messages};
use crate::notes::synthesis::Section;
use std::path::Path;

fn part(text: &str) -> Section {
    Section {
        handle: "part-a".to_owned(),
        heading: "Part A".to_owned(),
        line: 1,
        text: text.to_owned(),
    }
}

#[test]
fn a_summary_with_a_reference_is_worded_once_per_reference() {
    let lone = "[n](../knowledge/a/b.md) opens. [m](../knowledge/a/c.md)";
    assert_eq!(summary_messages(lone).len(), 2);
    let none: [String; 0] = [];
    assert_eq!(summary_messages(""), none);
    let quoted = "Plain words, a `[code](../knowledge/a/b.md)` span and an é.";
    assert_eq!(summary_messages(quoted), none);
    assert_eq!(
        summary_messages("Así `es`. [n](../knowledge/a/b.md)"),
        [
            "reference ../knowledge/a/b.md stands in the Summary, which is not a part: a reference stands after the sentence it supports, in a part"
        ]
    );
}

#[test]
fn a_part_with_no_text_lacks_its_sources_line() {
    let found = section_messages(Path::new("/nowhere"), &part("\n"), &[]).expect("judged");
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("the part must end with a `Sources:` line"));
}
