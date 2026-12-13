use super::current::{hash, is_current};
use crate::yaml::Value;

fn stamp(text: &str) -> Value {
    Value::Str(hash(text))
}

#[test]
fn a_missing_or_foreign_stamp_is_not_current() {
    assert_eq!(is_current(None, "Text."), Some(false));
    assert_eq!(is_current(Some(&Value::Null), "Text."), Some(false));
    assert_eq!(
        is_current(Some(&Value::Int("3".into())), "Text."),
        Some(false)
    );
    assert_eq!(
        is_current(Some(&Value::Str("u:0123456789".into())), "Text."),
        Some(false)
    );
}

#[test]
fn the_stamp_of_the_text_without_its_sources_line_is_current() {
    let text = "Queues order work.\n\nSources: experience 2026-11-30";
    assert_eq!(
        is_current(Some(&stamp("Queues order work.")), text),
        Some(true)
    );
    assert_eq!(is_current(Some(&stamp("Other.")), text), Some(false));
}

#[test]
fn a_link_in_the_body_needs_the_unit_parser_unless_the_stamp_matches() {
    let text = "See [a](../knowledge/x/a.md).\n\nSources: [a](../knowledge/x/a.md)";
    assert_eq!(
        is_current(Some(&Value::Str("0123456789".into())), text),
        None
    );
    assert_eq!(
        is_current(Some(&stamp("See [a](../knowledge/x/a.md).")), text),
        Some(true)
    );
}

#[test]
fn a_matching_stamp_on_a_linked_part_is_current_through_the_unit_parser() {
    let text = "See [a note](../knowledge/linked/a.md) here.\n";
    let target = "../knowledge/linked/a.md";
    let plain = crate::notes::synthesis::fingerprint(text).expect("a plain text is judged");
    let unit =
        crate::notes::synthesis::note_fingerprint(text, target).expect("a unit stamp is judged");
    for stamp in [plain, unit] {
        assert_eq!(
            crate::notes::synthesis::is_current(Some(&Value::Str(stamp)), text, target),
            Some(true)
        );
    }
}
