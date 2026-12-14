use super::*;

/// Values of `document.section_handle` (Python 3.15).
#[test]
fn a_handle_reads_non_ascii_letters_as_python_does() {
    for (heading, handle) in [
        ("Año nuevo", "ano-nuevo"),
        ("Ruta crítica", "ruta-critica"),
        ("Straße", "strae"),
        ("İstanbul", "istanbul"),
        ("ǅ Ǆ", "dz-dz"),
        ("ﬁne ① ２０", "fine-1-20"),
        ("日本語", ""),
        ("a日b", "ab"),
        ("Ünïcödé  ¡Hola!", "unicode-hola"),
        ("ΣΑΣ", ""),
        ("😀 ok", "ok"),
        ("Ａｂｃ", "abc"),
    ] {
        assert_eq!(handle_of(heading), handle, "{heading}");
    }
}

#[test]
fn a_heading_with_a_character_the_pythons_disagree_on_is_not_vouched() {
    assert!(vouched("Año 日本語 😀"));
    for heading in ["\u{209d}", "\u{a7f1}", "\u{1ccd6}"] {
        assert!(!vouched(heading), "{heading}");
    }
}

#[test]
fn the_unicode_tables_are_the_ones_the_unvouched_sweep_read() {
    assert_eq!(
        unicode_normalization::UNICODE_VERSION,
        (18, 0, 0),
        "the NFKD tables changed: redo the UNVOUCHED sweep against Python 3.12 to 3.15, then update this version"
    );
}
