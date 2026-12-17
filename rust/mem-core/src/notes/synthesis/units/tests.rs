use super::{fingerprint, unit_texts};

const N: &str = "../knowledge/queue/n1.md";

/// Expected values come from `units.fingerprint` and `units.units` of the Python engine.
#[test]
fn the_fingerprint_and_units_are_the_ones_python_computes() {
    let cases = [
        (
            format!(
                "Values have one owner.[a]({N}) Borrowing lends it.[a]({N})\n\nSources: [a]({N})"
            ),
            "d124cce79a",
            vec![
                format!("Values have one owner.[a]({N})"),
                format!("Borrowing lends it.[a]({N})"),
            ],
        ),
        (
            format!(
                "Fact one. [a]({N}), [b]({N})\n\n| a | b |\n| --- | --- |\n| x. | y [n]({N}) |"
            ),
            "7bcfaf5e38",
            vec![
                format!("Fact one. [a]({N}), [b]({N})"),
                "| a | b |".to_owned(),
                format!("| x. | y [n]({N}) |"),
            ],
        ),
        (
            format!("**What it is.** A fact [n]({N}) goes on.\nIntro:[a]({N})\n- one\n"),
            "998dfbe547",
            vec![
                format!("A fact [n]({N}) goes on."),
                format!("Intro:[a]({N})"),
                "one".to_owned(),
            ],
        ),
        (
            "Plain text only.".to_owned(),
            "63ee1666cb",
            vec!["Plain text only.".to_owned()],
        ),
        (String::new(), "e3b0c44298", Vec::new()),
        (
            "A\u{301}.".to_owned(),
            "851d4a2cbc",
            vec!["A\u{301}.".to_owned()],
        ),
    ];
    for (text, print, units) in cases {
        assert_eq!(fingerprint(&text).as_deref(), Some(print), "{text:?}");
        assert_eq!(
            unit_texts(&text),
            Some(units.iter().map(String::as_str).collect()),
            "{text:?}"
        );
    }
}

#[test]
fn a_percent_escape_into_a_hash_is_not_judged() {
    let text = "Fact.[a](../knowledge/q/n%23.md)";
    assert_eq!(fingerprint(text), None);
    assert_eq!(unit_texts(text), None);
}

#[test]
fn an_escape_decoded_into_a_replacement_character_is_judged() {
    let text = "Fact.[a](../knowledge/q/n%ff.md)";
    assert_eq!(unit_texts(text), Some(vec![text]));
    assert!(fingerprint(text).is_some());
}

#[test]
fn a_part_with_code_carriage_returns_or_known_accents_is_judged() {
    for text in [
        "Ñandú.",
        "Use `code`.",
        "Fact.\r\nMore.",
        "~~~\nx\n~~~",
        "Fact.[a](../knowledge/q/n%31.md)",
    ] {
        assert!(fingerprint(text).is_some(), "{text:?}");
        assert!(unit_texts(text).is_some(), "{text:?}");
    }
}

#[test]
fn a_part_with_no_code_or_accent_keeps_its_stamp() {
    assert_eq!(
        fingerprint("Values have one owner. Borrowing lends it.").as_deref(),
        Some("d124cce79a")
    );
}
