use super::*;

/// Values of `document.section_handle` (Python 3.12).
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
        ("Re\u{209d}ume", "reume"),
        ("\u{209d}", ""),
        ("a\u{a7f1}b \u{93e}", "ab"),
        ("x\u{1ccd6}y", "xy"),
    ] {
        assert_eq!(handle_of(heading), handle, "{heading}");
    }
}

#[test]
fn the_unicode_tables_are_the_ones_the_handles_were_checked_against() {
    assert_eq!(
        unicode_normalization::UNICODE_VERSION,
        (18, 0, 0),
        "the NFKD tables changed: check every character assigned in Unicode 15.0 against Python 3.12's NFKD, then update this version"
    );
}
