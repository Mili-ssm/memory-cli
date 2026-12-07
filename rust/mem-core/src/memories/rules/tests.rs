use super::choose::without_hedge;
use super::digest::{fingerprint, read_digest};
use super::start;
use crate::config::Env;
use crate::memories::Unsupported;

#[test]
fn a_trailing_hedge_clause_is_cut_with_its_separator() {
    for (text, kept) in [
        ("Pin it; seen once", "Pin it"),
        ("Pin it , this is provisional and seen once .", "Pin it"),
        ("Pin it;provisional.", "Pin it"),
        ("Stop. ; seen once", "Stop."),
        ("Pin it; this is provisional", "Pin it"),
    ] {
        assert_eq!(without_hedge(text), kept, "{text}");
    }
    for text in [
        "Pin it seen once",
        "Pin it; seen once now",
        "Pin it; Seen once",
        "Pin it; provisional..",
    ] {
        assert_eq!(without_hedge(text), text, "{text}");
    }
}

#[test]
fn a_fingerprint_collapses_white_space_like_python() {
    // values from `fingerprints._print`
    assert_eq!(fingerprint(&["a  b", "c"]), Ok("84eff4dfd72ff3f0".into()));
    assert_eq!(fingerprint(&["Café\u{a0}x"]), Ok("a4eba87b21bd1514".into()));
}

#[test]
fn a_digest_json_reads_entry_by_entry_and_defers_what_only_python_reads() {
    let dir = tempfile::tempdir().expect("a folder");
    let write =
        |text: &str| std::fs::write(dir.path().join("rules-digest.json"), text).expect("written");
    write(
        r#"{"topics": {"a": {"heading": "H", "of": "x", "lines": {"m": {"text": "T", "of": "y", "under": "x"}}}, "b": {"heading": "two\nlines", "of": "x", "lines": {}}}}"#,
    );
    let found = read_digest(Some(dir.path())).expect("read");
    assert!(!found.is_empty());
    write(r#"{"topics": {"b": {"heading": "two\nlines", "of": "x", "lines": {}}}}"#);
    assert!(read_digest(Some(dir.path())).expect("read").is_empty());
    write(r#"{"topics": "#);
    assert!(read_digest(Some(dir.path())).expect("read").is_empty());
    write(r#"{"topics": {}, "x": NaN}"#);
    assert_eq!(
        read_digest(Some(dir.path())),
        Err(Unsupported::new("a digest file only Python's json reads"))
    );
    assert!(read_digest(None).expect("read").is_empty());
}

#[test]
fn rules_off_prints_nothing() {
    let env = Env::from_pairs([("MEM_LOADED_RULES", "off")]);
    let found = start(&[], &[], "2026-12-05", &env).expect("start");
    assert!(found.lines.is_empty() && found.worse.is_empty());
}
