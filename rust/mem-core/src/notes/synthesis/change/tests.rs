use super::{Added, add_reference};

const N: &str = "../knowledge/q/n.md";
const M: &str = "../knowledge/q/m.md";

fn add(text: &str, n: usize, target: &str) -> Option<Added> {
    let dir = tempfile::tempdir().expect("tempdir");
    add_reference(&dir.path().join("syntheses"), text, n, target)
}

fn text(result: Option<Added>) -> String {
    match result {
        Some(Added::Text(text)) => text,
        other => panic!("{other:?}"),
    }
}

fn refused(result: Option<Added>) -> String {
    match result {
        Some(Added::Refused(why)) => why,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_reference_goes_at_the_end_of_the_unit_after_those_already_there() {
    let part = format!("One.[m]({M}) Two.\n\nSources: [n]({N}), [m]({M})");
    assert_eq!(
        text(add(&part, 1, N)),
        format!("One.[m]({M}) [n]({N}) Two.\n\nSources: [n]({N}), [m]({M})")
    );
    assert_eq!(
        text(add(&part, 2, N)),
        format!("One.[m]({M}) Two. [n]({N})\n\nSources: [n]({N}), [m]({M})")
    );
}

#[test]
fn the_label_and_target_are_those_of_the_sources_line() {
    let part = "Fact.\n\nSources: [the note](../knowledge/./q/n.md)";
    assert_eq!(
        text(add(part, 1, N)),
        "Fact. [the note](../knowledge/./q/n.md)\n\nSources: [the note](../knowledge/./q/n.md)"
    );
}

#[test]
fn every_refusal_has_pythons_words() {
    let part = format!(
        "One.[n]({N})\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\nSources: [n]({N}), [m]({M})"
    );
    assert_eq!(
        refused(add(&part, 1, N)),
        format!("unit 1 already carries {N}")
    );
    assert_eq!(refused(add(&part, 2, M)), "unit 2 is a table row");
    assert_eq!(refused(add(&part, 9, M)), "the part has no unit 9");
    let unlisted = format!("One.\n\nSources: [m]({M})");
    assert_eq!(
        refused(add(&unlisted, 1, N)),
        format!("{N} is not on the part's Sources line")
    );
}

#[test]
fn a_part_or_link_that_is_not_judged_gives_none() {
    for part in [
        format!("One caf\u{e9}.\n\nSources: [n]({N})"),
        format!("One `code`.\n\nSources: [n]({N})"),
        format!("One.[m](../knowledge/q/m%20x.md)\n\nSources: [n]({N})"),
    ] {
        assert_eq!(add(&part, 1, N), None, "{part:?}");
    }
    let escaped = format!("One.\n\nSources: [n]({N}), [x](../knowledge/q/m%20x.md)");
    assert_eq!(add(&escaped, 1, N), None);
}
