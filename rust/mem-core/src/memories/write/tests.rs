use super::{UpdateError, update, writable};
use crate::memories::{Memory, Scope, load_memories};
use crate::yaml::Value;

const RECORD: &str = "kind: lesson\nclaim: A claim\ncreated: 2026-12-01\nobserved: 1\nstatus: active\nvalid_until: 2027-01-01\nsources:\n- s1\n";

fn load(text: &str) -> (tempfile::TempDir, Memory) {
    let dir = tempfile::tempdir().expect("a folder");
    std::fs::write(dir.path().join("a.md"), text).expect("a file");
    let memory = load_memories(dir.path(), Scope::Global).remove(0);
    (dir, memory)
}

fn text(memory: &Memory) -> String {
    std::fs::read_to_string(memory.path.as_ref().expect("a path")).expect("readable")
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the value of a change that sets a key"
)]
fn s(text: &str) -> Option<Value> {
    Some(Value::Str(text.to_owned()))
}

fn changes(pairs: Vec<(&str, Option<Value>)>) -> Vec<(String, Option<Value>)> {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

#[test]
fn a_changed_date_is_quoted_an_untouched_one_stays_a_date_and_a_new_key_goes_last() {
    let (_dir, memory) = load(&format!("---\n{RECORD}---\nbody\n"));
    let done = update(
        &memory,
        "2026-12-06",
        &changes(vec![
            ("observed", Some(Value::Int("2".into()))),
            ("last_observed", Some(Value::Date("2026-12-06".into()))),
        ]),
    )
    .expect("written");
    assert_eq!(
        text(&memory),
        "---\nkind: lesson\nclaim: A claim\ncreated: 2026-12-01\nobserved: 2\nstatus: active\nvalid_until: 2027-01-01\nsources:\n- s1\nlast_observed: '2026-12-06'\n---\nbody\n"
    );
    assert_eq!(done.observed, "2");
    assert_eq!(done.last_observed.as_deref(), Some("2026-12-06"));
}

#[test]
fn none_removes_a_key_and_the_mark_follows_the_date() {
    let (_dir, memory) = load(&format!("---\n{RECORD}last_observed: 2026-12-02\n---\nb\n"));
    update(
        &memory,
        "2026-12-06",
        &changes(vec![
            ("last_observed", None),
            ("valid_until_set", s("manual")),
            ("valid_until", Some(Value::Date("2027-02-02".into()))),
        ]),
    )
    .expect("written");
    assert_eq!(
        text(&memory),
        "---\nkind: lesson\nclaim: A claim\ncreated: 2026-12-01\nobserved: 1\nstatus: active\nvalid_until: '2027-02-02'\nvalid_until_set: manual\nsources:\n- s1\n---\nb\n"
    );
}

#[test]
fn bom_crlf_an_unterminated_fence_and_the_body_survive_byte_for_byte() {
    let crlf = RECORD.replace('\n', "\r\n");
    let (_dir, memory) = load(&format!("\u{feff}---\r\n{crlf}---\r\nline\r\n\r\nend"));
    update(
        &memory,
        "2026-12-06",
        &changes(vec![("observed", Some(Value::Int("5".into())))]),
    )
    .expect("written");
    let written = text(&memory);
    assert!(
        written.starts_with("\u{feff}---\r\nkind: lesson\r\n"),
        "{written:?}"
    );
    assert!(written.contains("observed: 5\r\n"), "{written:?}");
    assert!(written.ends_with("---\r\nline\r\n\r\nend"), "{written:?}");
    let (_dir, bare) = load(&format!("---\n{RECORD}---"));
    update(&bare, "2026-12-06", &changes(vec![("body", s("new\n"))])).expect("written");
    assert_eq!(text(&bare), format!("---\n{RECORD}---\nnew\n"));
}

#[test]
fn a_new_short_form_adds_a_version_dated_today_and_keeps_the_earlier_ones() {
    let (_dir, memory) = load(&format!(
        "---\n{RECORD}short: old one\nversions:\n- 2026-12-01 old one\n---\nb\n"
    ));
    update(
        &memory,
        "2026-12-06",
        &changes(vec![("short", s("new one"))]),
    )
    .expect("written");
    let written = text(&memory);
    assert!(
        written.contains("short: new one\nversions:\n- 2026-12-01 old one\n- 2026-12-06 new one\n"),
        "{written}"
    );
}

#[test]
fn a_file_that_is_no_memory_is_refused_with_pythons_error_and_left_alone() {
    let (_dir, memory) = load("no frontmatter\n");
    let Err(UpdateError::Python(error)) = update(&memory, "2026-12-06", &[]) else {
        panic!("not refused");
    };
    assert_eq!(error.text(), "ValueError: no YAML frontmatter");
    assert_eq!(text(&memory), "no frontmatter\n");
}

#[test]
fn a_datetime_left_in_the_record_is_written_back_as_pyyaml_writes_it() {
    let (_dir, memory) = load(&format!(
        "---\n{RECORD}stamp: 2026-12-01T10:00:00+02:00\n---\nb\n"
    ));
    assert!(writable(&memory).is_ok());
    let rewritten = update(&memory, "2026-12-06", &[]).expect("written");
    assert!(
        text(&rewritten).contains("stamp: 2026-12-01 10:00:00+02:00\n"),
        "{}",
        text(&rewritten)
    );
    let (_dir, plain) = load("no frontmatter\n");
    assert!(
        writable(&plain).is_ok(),
        "Python's own refusals are not deferrals"
    );
}

#[test]
fn an_empty_short_form_is_no_implicit_version_like_pythons_version_list() {
    let (_dir, mut memory) = load(&format!("---\n{RECORD}---\nb\n"));
    memory.short = Some(String::new());
    memory.released = Some("2026-12-01".into());
    assert_eq!(super::version_list(&memory), Vec::<(String, String)>::new());
    memory.short = Some("old one".into());
    assert_eq!(
        super::version_list(&memory),
        vec![("2026-12-01".to_owned(), "old one".to_owned())]
    );
}
