use super::{Found, parse};

fn targets(text: &str) -> Vec<String> {
    let found = parse(text);
    assert!(!found.orphan && !found.unjudged, "{text:?}");
    found.targets
}

const N: &str = "../knowledge/a/b.md";

#[test]
fn a_reference_after_its_sentence_or_inside_it_belongs_to_the_unit() {
    for text in [
        format!("Fact.[note]({N})\n"),
        format!("Fact. [note]({N})\n"),
        format!("Fact [note]({N}) goes on.\n"),
        format!("Fact [note]({N})\n"),
        format!("Fact.\"[note]({N})\n"),
        format!("- Fact.[note]({N})\n"),
        format!("1. Fact.[note]({N}#frag)\n"),
        format!("| a | b [note]({N}) |\n"),
        format!("Fact; see e.g. other.[note]({N})\n"),
        format!("Fact, et al.[n]({N})\n\nSources: experience 2026-12-01\n"),
    ] {
        assert_eq!(targets(&text).len(), 1, "{text:?}");
    }
}

#[test]
fn a_reference_with_no_sentence_before_it_is_an_orphan() {
    for text in [
        format!("[note]({N}) Fact.\n"),
        format!("[note]({N})\n"),
        format!("- [note]({N}) Fact.\n"),
        format!("**What it is.** [note]({N}) Fact.\n"),
        format!("**Label [x]({N}).** Fact.\n"),
        format!("Fact.\n\n[a]({N}), [b]({N})\n"),
    ] {
        assert!(parse(&text).orphan, "{text:?}");
    }
}

#[test]
fn only_links_into_the_note_folders_are_references() {
    let text = "A [b](c.md) and [d](https://e.org/x.md) and [e](../notes/x.md) and [f](/knowledge/x/y.md).\n";
    let found = parse(text);
    assert_eq!(found.units, [(0, text.len() - 1)]);
    assert_eq!(found.body_end, text.len());
    assert_eq!(
        found,
        Found {
            units: found.units.clone(),
            body_end: text.len(),
            ..Found::default()
        }
    );
    assert_eq!(targets("A [b](./../knowledge/./a/../a/b.md).\n").len(), 1);
    assert_eq!(targets("A [b](../knowledge/x).\n").len(), 0);
}

#[test]
fn the_sources_line_is_no_body() {
    let text = format!("A.\n\nSources: [n]({N}), experience 2026-12-01\n");
    let found = parse(&text);
    assert_eq!(found.units, [(0, 2)]);
    assert_eq!(
        found.body_end, 4,
        "the body ends where the Sources line starts"
    );
    assert_eq!(
        found,
        Found {
            units: found.units.clone(),
            body_end: 4,
            ..Found::default()
        }
    );
}

#[test]
fn a_percent_escape_in_a_link_is_not_judged() {
    assert!(parse("A [b](%2e%2e/knowledge/a/b.md).\n").unjudged);
}

#[test]
fn a_table_row_holds_every_reference_of_the_line() {
    let text = format!("| [a]({N}) | [b]({N}) |\n|---|---|\n");
    assert_eq!(targets(&text), [N, N]);
}
