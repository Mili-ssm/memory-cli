use super::{DetachRequest, detach_note};
use crate::config::Env;
use crate::memories::Outcome;
use std::path::Path;

fn store(text: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("mem-store.yaml"), "{}\n").expect("marker");
    std::fs::create_dir_all(dir.path().join("knowledge/cache")).expect("folder");
    std::fs::write(dir.path().join("knowledge/cache/lru.md"), text).expect("note");
    dir
}

fn run(dir: &Path, note: &str) -> (String, String, i32) {
    let env = Env::from_pairs([("MEM_TEST_CLOCK", "1")]);
    let outcome = detach_note(&DetachRequest {
        env: &env,
        store: Some(dir),
        cwd: None,
        note,
    });
    match outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => (stdout, stderr, code),
        Outcome::Defer(_) => ("defer".into(), String::new(), -1),
    }
}

const LINKED: &str =
    "---\nclaim: C\npart_of: \"s#one\"\npart_of_hash: \"u:1\"\nupdated: '2026-12-01'\n---\n\nB\n";

#[test]
fn the_link_and_its_hash_go_and_the_undo_is_logged_first() {
    let dir = store(LINKED);
    let (out, err, code) = run(dir.path(), "lru");
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("lru\tdetached from s:s#one\n", "", 0)
    );
    let text = std::fs::read_to_string(dir.path().join("knowledge/cache/lru.md")).expect("note");
    assert_eq!(text, "---\nclaim: C\nupdated: '2026-12-01'\n---\n\nB\n");
    let log = std::fs::read_to_string(dir.path().join(".curation-log")).expect("log");
    assert!(log.contains("\"action\": \"detach\", \"handle\": \"knowledge/cache/lru.md\", \"before\": \"---\\nclaim: C"));
}

#[test]
fn a_note_that_is_not_part_of_a_synthesis_or_is_not_there_is_refused() {
    let dir = store("---\nclaim: C\n---\n\nB\n");
    assert_eq!(
        run(dir.path(), "lru").1,
        "mem: lru is not part of a synthesis\n"
    );
    assert_eq!(run(dir.path(), "nothing").1, "mem: no note nothing\n");
    assert!(!dir.path().join(".curation-log").exists());
}

#[test]
fn a_note_with_a_carriage_return_is_refused_as_python_refuses_it() {
    let dir = store(&LINKED.replace('\n', "\r\n"));
    let (_, err, code) = run(dir.path(), "lru");
    assert_eq!(code, 2);
    assert!(
        err.ends_with("has CRLF line ends: convert it to LF first\n"),
        "{err}"
    );
}
