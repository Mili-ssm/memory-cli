use super::{Added, Proposal, add_reference, change_references};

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
fn a_combining_mark_is_judged_as_python_judges_it() {
    // Expected value from `change_references` of `syntheses/edit.py` on the same part.
    let part = format!("One \u{301}.\n\nSources: [n]({N})");
    assert_eq!(
        text(add(&part, 1, N)),
        format!("One \u{301}. [n]({N})\n\nSources: [n]({N})")
    );
}

#[test]
fn a_percent_escape_into_a_hash_is_still_handed_over() {
    // Python applies these; this port does not read the escape yet (post-parity list), so it hands over.
    for part in [
        format!("One.[m](../knowledge/q/m%23.md)\n\nSources: [n]({N})"),
        format!("One.\n\nSources: [n]({N}), [x](../knowledge/q/m%23.md)"),
    ] {
        assert_eq!(add(&part, 1, N), None, "{part:?}");
    }
}

// Expected values of the duplicate check come from `change_references` of `syntheses/edit.py` on the same parts.

#[test]
fn a_reference_in_another_unit_does_not_stop_the_add() {
    let part = format!("One.[n]({N}) Two.\n\nSources: [n]({N}), [m]({M})");
    assert_eq!(
        text(add(&part, 2, N)),
        format!("One.[n]({N}) Two. [n]({N})\n\nSources: [n]({N}), [m]({M})")
    );
}

#[test]
fn the_same_target_under_another_label_counts_as_carried() {
    let part = format!("One.[x]({N}) Two.\n\nSources: [n]({N}), [m]({M})");
    assert_eq!(
        refused(add(&part, 1, N)),
        format!("unit 1 already carries {N}")
    );
}

#[test]
fn a_reference_at_the_end_of_the_unit_counts_and_one_just_after_it_does_not() {
    let sources = format!("Sources: [n]({N}), [m]({M})");
    let at_end = format!("One. Two [n]({N})\n\n{sources}");
    assert_eq!(
        refused(add(&at_end, 2, N)),
        format!("unit 2 already carries {N}")
    );
    let orphan_after = format!("One.\n\n[n]({N}) Two.\n\n{sources}");
    assert_eq!(
        text(add(&orphan_after, 1, N)),
        format!("One. [n]({N})\n\n[n]({N}) Two.\n\n{sources}")
    );
    let next_line = format!("One.\n[n]({N}) Two.\n\n{sources}");
    assert_eq!(
        text(add(&next_line, 1, N)),
        format!("One. [n]({N})\n[n]({N}) Two.\n\n{sources}")
    );
}

#[test]
fn a_trailing_reference_is_removed_with_its_gap_and_one_inside_the_sentence_is_refused() {
    let part = format!(
        "One.[m]({M}), [n]({N}) Two with [n]({N}) inside it.\n\nSources: [n]({N}), [m]({M})"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().join("syntheses");
    let one = |unit, target| {
        let proposal = Proposal {
            unit,
            add: false,
            target,
        };
        change_references(&base, &part, &[proposal]).expect("judged")
    };
    let (text, reasons) = one(1, N);
    assert_eq!(reasons, [None]);
    assert!(
        text.starts_with(&format!("One. [m]({M}) Two with")),
        "{text}"
    );
    let (_, reasons) = one(2, N);
    assert_eq!(
        reasons,
        [Some(format!(
            "the reference to {N} in unit 2 is inside the sentence: it is part of its words"
        ))]
    );
    let (_, reasons) = one(1, "../knowledge/q/x.md");
    assert_eq!(
        reasons,
        [Some(
            "../knowledge/q/x.md is not on the part's Sources line".to_owned()
        )]
    );
}

#[test]
fn the_same_change_twice_is_refused_the_second_time() {
    let part = format!("One. Two.\n\nSources: [n]({N})");
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().join("syntheses");
    let add = Proposal {
        unit: 2,
        add: true,
        target: N,
    };
    let (text, reasons) = change_references(&base, &part, &[add, add]).expect("judged");
    assert_eq!(
        reasons,
        [
            None,
            Some(format!(
                "the unit is already changed by an earlier line for {N}"
            ))
        ]
    );
    assert!(text.contains(&format!("Two. [n]({N})")));
}
