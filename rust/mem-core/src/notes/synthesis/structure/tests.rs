use super::{Action, SectionRequest, path_order, restructure_section};
use crate::config::Env;
use crate::memories::Outcome;
use std::cmp::Ordering;
use std::path::Path;

const SYNTHESIS: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nS.\n\n## One\n\nA.\n\n## Two\n\nB.\n";

fn note(part_of: &str) -> String {
    format!(
        "---\nclaim: C\nupdated: '2026-12-01'\npart_of: \"{part_of}\"\npart_of_hash: \"u:1\"\n---\n\nB\n"
    )
}

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |rel: &str, text: &str| {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("file");
    };
    write("mem-store.yaml", "{}\n");
    write("topics.yaml", "a: {}\n");
    write("syntheses/s.md", SYNTHESIS);
    write("knowledge/cache-x/d.md", &note("s#one"));
    write("knowledge/cache/c.md", &note("s#one"));
    write("knowledge/cache/b.md", &note("s#one"));
    write("knowledge/cache/other.md", &note("s#two"));
    dir
}

fn run(dir: &Path, action: Action, target: &str) -> (String, String, i32) {
    let home = dir.join("home");
    let env = Env::from_pairs([
        ("MEM_TEST_CLOCK", "1"),
        ("HOME", home.to_str().expect("utf-8")),
        ("XDG_CONFIG_HOME", home.to_str().expect("utf-8")),
    ]);
    let group = || Some("0".repeat(32));
    let outcome = restructure_section(&SectionRequest {
        env: &env,
        store: Some(dir),
        cwd: None,
        action,
        target,
        today: "2026-12-09",
        new_group: &group,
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

fn read(dir: &Path, rel: &str) -> String {
    std::fs::read_to_string(dir.join(rel)).expect("read")
}

#[test]
fn a_path_sorts_by_its_components_as_python_sorts_a_path() {
    // as strings `cache-x/d` < `cache/b` (`-` is before `/`); as paths the folder `cache` comes first
    assert_eq!(
        path_order("knowledge/cache/b.md", "knowledge/cache-x/d.md"),
        Ordering::Less
    );
    assert_eq!(path_order("a/b", "a/b"), Ordering::Equal);
}

#[test]
fn a_rename_moves_the_notes_in_path_order_and_logs_one_group() {
    let dir = store();
    let (out, err, code) = run(
        dir.path(),
        Action::Rename {
            heading: "First",
            approved: false,
        },
        "s:s#one",
    );
    assert_eq!((err.as_str(), code), ("", 0));
    assert_eq!(
        out,
        "s:s#first\trenamed from one\nb\tpart of s:s#first\nc\tpart of s:s#first\nd\tpart of s:s#first\n"
    );
    assert!(read(dir.path(), "syntheses/s.md").contains("## First\n\nA.\n"));
    assert!(
        read(dir.path(), "knowledge/cache-x/d.md")
            .contains("\npart_of: s#first\npart_of_hash: \"u:1\"\n")
    );
    assert!(read(dir.path(), "knowledge/cache/other.md").contains("part_of: \"s#two\""));
    let log = read(dir.path(), ".curation-log");
    let handles: Vec<&str> = log
        .lines()
        .map(|line| {
            line.split("\"handle\": \"")
                .nth(1)
                .and_then(|r| r.split('"').next())
                .expect("handle")
        })
        .collect();
    assert_eq!(
        handles,
        [
            "syntheses/s.md",
            "knowledge/cache/b.md",
            "knowledge/cache/c.md",
            "knowledge/cache-x/d.md"
        ]
    );
    assert!(
        log.lines()
            .all(|line| line.contains(&format!("\"group\": \"{}\"", "0".repeat(32))))
    );
}

#[test]
fn a_removal_detaches_the_notes_and_leaves_the_others() {
    let dir = store();
    let (out, _, code) = run(dir.path(), Action::Remove, "s:s#one");
    assert_eq!(code, 0);
    assert!(out.starts_with("s:s#one\tremoved\nb\tdetached from s:s#one\n"));
    assert!(!read(dir.path(), "syntheses/s.md").contains("One"));
    assert!(!read(dir.path(), "knowledge/cache/b.md").contains("part_of"));
    assert!(read(dir.path(), "knowledge/cache/other.md").contains("part_of"));
}

#[test]
fn a_refusal_writes_nothing() {
    let dir = store();
    for (action, target, message) in [
        (
            Action::Remove,
            "s:s#summary",
            "the summary cannot be renamed or removed",
        ),
        (
            Action::Remove,
            "s:s",
            "remove takes s:<handle>#<section handle>",
        ),
        (
            Action::Remove,
            "s:none#one",
            "no synthesis named s:none#one",
        ),
    ] {
        let (out, err, code) = run(dir.path(), action, target);
        assert_eq!(
            (out.as_str(), err.as_str(), code),
            ("", format!("mem: {message}\n").as_str(), 2)
        );
    }
    assert_eq!(read(dir.path(), "syntheses/s.md"), SYNTHESIS);
    assert!(!dir.path().join(".curation-log").exists());
}

#[test]
fn a_member_with_a_carriage_return_is_refused_as_python_refuses_it() {
    let dir = store();
    std::fs::write(
        dir.path().join("knowledge/cache/b.md"),
        note("s#one").replace('\n', "\r\n"),
    )
    .expect("crlf");
    assert_eq!(run(dir.path(), Action::Remove, "s:s#one").2, 2);
    assert_eq!(read(dir.path(), "syntheses/s.md"), SYNTHESIS);
}
