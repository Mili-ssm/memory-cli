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
