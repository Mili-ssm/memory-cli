use super::{ListError, fold, parse_term, read_terms, secret_in, term_hits};

#[test]
fn a_secret_is_named_by_the_first_pattern_in_python_order() {
    assert_eq!(
        secret_in(&["see risk-parity-aaaaaaaaaaaaaaaaaaaaaaaa"]),
        None
    );
    assert_eq!(secret_in(&["sk-aaaaaaaaaaaaaaaaaaaa"]), Some("API key"));
    assert_eq!(secret_in(&["sk-aaaaaaaaaaaaaaaaaaa"]), None);
    // a `sk-` inside the run of an earlier one is still after a non-alphanumeric character
    assert_eq!(
        secret_in(&["xsk-a_sk-bbbbbbbbbbbbbbbbbbbb"]),
        Some("API key")
    );
    assert_eq!(
        secret_in(&["https://u:p@h sk-aaaaaaaaaaaaaaaaaaaa"]),
        Some("API key")
    );
    assert_eq!(
        secret_in(&["token=", "abcdefgh1"]),
        Some("secret assignment")
    );
}

#[test]
fn a_placeholder_value_hides_what_it_consumes() {
    assert_eq!(
        secret_in(&["token=changeme token=realsecret12"]),
        Some("secret assignment")
    );
    assert_eq!(secret_in(&["token=changeme_token=realsecret12"]), None);
    assert_eq!(secret_in(&["token=<your-token>"]), None);
    assert_eq!(
        secret_in(&["pa\u{17f}\u{17f}word=abcdefgh"]),
        Some("secret assignment")
    );
}

#[test]
fn a_term_line_is_hard_soft_or_soft_of_a_kind() {
    let term = |raw| parse_term(raw, 3).expect("a term");
    assert!(!term("acme").soft);
    assert_eq!(term("soft: Acme ").text, "Acme");
    assert_eq!(term("soft[rule]: x").kind.as_deref(), Some("rule"));
    assert!(!term("soft[Rule]: x").soft);
    assert!(!term("soft [rule]: x").soft);
    assert_eq!(parse_term("  # note", 1), None);
    assert_eq!(parse_term(" \u{a0} ", 1), None);
}

#[test]
fn the_list_is_read_as_python_reads_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("forbidden-terms");
    assert_eq!(read_terms(&path), Ok(Vec::new()));
    std::fs::write(&path, b"\xef\xbb\xbf# c\r\nacme\rsoft: b\xe2\x80\xa8last").expect("written");
    let terms = read_terms(&path).expect("read");
    let found: Vec<_> = terms
        .iter()
        .map(|t| (t.line, t.text.as_str(), t.soft))
        .collect();
    assert_eq!(
        found,
        [(2, "acme", false), (3, "b", true), (4, "last", false)]
    );
    std::fs::write(&path, b"ok\n\xff\n").expect("written");
    assert_eq!(read_terms(&path), Err(ListError::Unreadable));
}

#[test]
fn text_is_folded_without_case_accents_or_line_breaks() {
    assert_eq!(
        fold("Stra\u{df}e  CAF\u{c9}\ncafe\u{301}"),
        Ok("strasse cafe cafe".to_owned())
    );
    let terms = [parse_term("secret project", 1).expect("a term")];
    assert_eq!(
        term_hits(&["a SECRET\nPROJECT"], &terms, None)
            .expect("sure")
            .len(),
        1
    );
    assert_eq!(
        term_hits(&["secret", "project"], &terms, None)
            .expect("sure")
            .len(),
        1
    );
    assert!(fold("\u{1e6e3}").is_err());
}
