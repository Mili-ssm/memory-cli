use super::edit_guard;
use crate::notes::synthesis::section::Refused;

const N: &str = "../knowledge/q/n.md";

fn message(result: Result<(), Refused>) -> String {
    match result {
        Err(Refused::Message(text)) => text,
        other => panic!("{other:?}"),
    }
}

fn guard(old: &str, new: &str) -> Result<(), Refused> {
    edit_guard(old, new, (false, false))
}

#[test]
fn a_text_that_drops_over_a_fifth_of_the_words_is_refused_unless_lifted() {
    let old = "One two three four five six seven eight nine ten.\n\nSources: experience 2026-11-30";
    let new = "One two three four five six.\n\nSources: experience 2026-11-30";
    assert_eq!(
        message(guard(old, new)),
        "the new text drops 4 words and 1 sentences; use --shrink if that is meant."
    );
    assert!(edit_guard(old, new, (true, false)).is_ok());
}

#[test]
fn a_dropped_link_is_named() {
    let old =
        format!("Plain words stay the same here.\n\nSources: [n]({N}), [m](../knowledge/q/m.md)");
    let new = format!("Plain words stay the same here.\n\nSources: [n]({N})");
    assert_eq!(
        message(guard(&old, &new)),
        "the new text drops 1 words and the links ../knowledge/q/m.md; use --shrink if that is meant."
    );
}

#[test]
fn a_reference_dropped_from_a_sentence_kept_word_for_word_is_refused_unless_lifted() {
    let old = format!("Caches evict old entries. [n]({N})\n\nSources: [n]({N})");
    let new = format!("Caches evict old entries.\n\nSources: [n]({N})");
    assert_eq!(
        message(guard(&old, &new)),
        format!(
            "the new text drops the reference {N} from a sentence it keeps unchanged (unit 1: 'Caches evict old entries.'); use --drop-references if that is meant."
        )
    );
    assert!(edit_guard(&old, &new, (false, true)).is_ok());
}

#[test]
fn a_text_written_from_the_readers_form_is_refused() {
    let old = format!("Caches evict old entries. [n]({N})\n\nSources: [x](../knowledge/q/x.md)");
    let new = "Caches evict old entries. [n]\n\nSources: [x](../knowledge/q/x.md)";
    assert!(
        message(guard(&old, new)).starts_with("the new text has only the number or label of a reference of the stored part (unit 1: 'Caches evict old entries.')")
    );
}

#[test]
fn code_and_accents_in_a_part_with_references_are_judged() {
    let old = format!("Una `caché` se vacía. [n]({N})\n\nSources: [n]({N})");
    let dropped = format!("Una `caché` se vacía.\n\nSources: [n]({N})");
    assert!(guard(&old, &old).is_ok());
    assert!(message(guard(&old, &dropped)).contains("reference"));
}

#[test]
fn a_unit_with_a_sources_line_inside_is_shown_with_its_notes_numbered() {
    let unit = "Fact stands. [n](../knowledge/q/n.md)\nSources: [m](../knowledge/q/m.md) and [n](../knowledge/q/n.md)";
    let numbers = ["../knowledge/q/n.md".to_owned()];
    assert_eq!(
        super::shown(unit, &numbers).expect("judged"),
        "Fact stands. [1]\nSources: [m](../knowledge/q/m.md) and [1] [n](../knowledge/q/n.md)"
    );
}
