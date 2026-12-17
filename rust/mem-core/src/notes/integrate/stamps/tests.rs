use super::{BadLog, Stamps, entry_keys, integrate_stamps, stamps_of};
use crate::platform::file_journal::sha256_hex;

fn entry(action: &str, handle: &str, before: &str, after: &str) -> String {
    format!(
        "{{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"{action}\", \"handle\": \"{handle}\", \"before\": \"{before}\", \"after\": \"{after}\"}}"
    )
}

fn digest_of(text: &str, handle: &str) -> Option<String> {
    stamps_of(text).unwrap().digest(handle).map(str::to_owned)
}

#[test]
fn the_newest_live_integrate_entry_gives_the_digest() {
    let text = format!(
        "{}\n{}\n",
        entry("integrate", "a.md", "x", "first"),
        entry("integrate", "a.md", "x", "second")
    );
    assert_eq!(digest_of(&text, "a.md").as_deref(), Some("second"));
    // a newer live entry of another action hides it
    let text = format!("{}{}\n", text, entry("confirm", "a.md", "x", "third"));
    assert_eq!(digest_of(&text, "a.md"), None);
    assert_eq!(digest_of(&text, "b.md"), None);
}

#[test]
fn an_undone_integrate_entry_stamps_the_text_it_put_back() {
    let first = entry("integrate", "a.md", "old", "new");
    let key = entry_keys(&[first.as_str()]).remove(0);
    let marker =
        format!("{{\"action\": \"restore\", \"handle\": \"a.md\", \"undone\": \"{key}\"}}");
    let text = format!("{first}\n{marker}\n");
    assert_eq!(digest_of(&text, "a.md"), Some(sha256_hex(b"old")));
    // by the line number of an older version
    let marker = "{\"action\": \"restore\", \"handle\": \"a.md\", \"undone\": 0}";
    let text = format!("{first}\n{marker}\n");
    assert_eq!(digest_of(&text, "a.md"), Some(sha256_hex(b"old")));
}

#[test]
fn an_after_that_is_not_text_never_equals_a_digest() {
    let text = "{\"action\": \"integrate\", \"handle\": \"a.md\", \"after\": 5}\n";
    assert_eq!(digest_of(text, "a.md").as_deref(), Some(""));
}

#[test]
fn lines_that_are_no_entry_are_skipped_and_carriage_returns_read_as_line_ends() {
    let good = entry("integrate", "a.md", "x", "d");
    let text = format!("not json\n[1]\n{{\"handle\": 3}}\n\n{good}\n");
    assert_eq!(digest_of(&text, "a.md").as_deref(), Some("d"));
    let crlf = crate::py::universal_newlines(&format!("{good}\r\n"));
    assert_eq!(digest_of(&crlf, "a.md").as_deref(), Some("d"));
}

#[test]
fn a_log_python_reads_and_this_port_tolerates_gives_the_same_stamps() {
    let integrate = entry("integrate", "a.md", "b", "d");
    let undone = |marker: &str| {
        let text = format!(
            "\n{integrate}\n{{\"action\": \"restore\", \"handle\": \"a.md\", \"undone\": {marker}}}\n"
        );
        digest_of(&text, "a.md")
    };
    let before = Some(sha256_hex(b"b"));
    // a float names the line of its whole value, as `1.0 == 1` in Python's lookup; any other float names none
    assert_eq!(undone("1.0"), before);
    assert_eq!(undone("0.5"), Some("d".to_owned()));
    for text in [
        "{\"handle\": \"a.md\", \"x\": NaN}\n",
        "{\"handle\": \"a.md\", \"x\": \"\\ud800\"}\n",
    ] {
        assert!(stamps_of(text).is_ok(), "{text}");
    }
}

#[test]
fn what_only_python_reads_goes_to_python_and_what_crashes_it_is_refused() {
    for text in [
        "{\"handle\": \"a\", \"x\": 1e999}\n",
        "{\"action\": \"restore\", \"handle\": \"a\", \"undone\": true}\n",
    ] {
        assert!(matches!(stamps_of(text), Err(BadLog::Python(_))), "{text}");
    }
    for text in [
        "{\"action\": \"restore\", \"handle\": \"a\", \"undone\": [1]}\n",
        "{\"action\": \"restore\", \"handle\": \"a\", \"undone\": {}}\n",
    ] {
        assert!(matches!(stamps_of(text), Err(BadLog::Broken(_))), "{text}");
    }
}

#[test]
fn a_missing_or_unreadable_log_has_no_stamps_and_a_log_that_is_not_utf8_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(integrate_stamps(dir.path()), Ok(Stamps::default()));
    std::fs::create_dir(dir.path().join(".curation-log")).unwrap();
    assert_eq!(integrate_stamps(dir.path()), Ok(Stamps::default()));
    std::fs::remove_dir(dir.path().join(".curation-log")).unwrap();
    std::fs::write(dir.path().join(".curation-log"), b"\xff\n").unwrap();
    assert!(matches!(
        integrate_stamps(dir.path()),
        Err(BadLog::Broken(_))
    ));
}
