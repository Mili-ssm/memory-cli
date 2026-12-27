use super::list_syntheses;
use crate::memories::Outcome;

fn synthesis(title: &str, topics: &str, updated: &str, parts: &str) -> String {
    format!(
        "---\ntitle: {title}\ntopics: {topics}\ncreated: '2026-12-01'\nupdated: {updated}\n---\n\n## Summary\n\nx\n{parts}"
    )
}

fn store(files: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("syntheses")).expect("folder");
    std::fs::write(
        dir.path().join("topics.yaml"),
        "cache: {}\nqueue: {parent: cache}\nnet: {}\n",
    )
    .expect("topics");
    for (name, text) in files {
        std::fs::write(dir.path().join("syntheses").join(name), text).expect("file");
    }
    dir
}

fn stdout(outcome: Outcome) -> String {
    match outcome {
        Outcome::Done {
            stdout, code: 0, ..
        } => stdout,
        _ => panic!("answered"),
    }
}

#[test]
fn a_line_per_synthesis_in_handle_order_with_the_parts_but_not_the_summary() {
    let dir = store(&[
        (
            "b.md",
            synthesis(
                "  Bee  ",
                "[net]",
                "2026-12-02",
                "\n## One\n\ny\n\n## Two\n\nz\n",
            ),
        ),
        ("a.md", synthesis("Ay", "[cache]", "'2026-12-03'", "")),
    ]);
    assert_eq!(
        stdout(list_syntheses(dir.path(), None)),
        "s:a\t0 parts, updated 2026-12-03\tAy\ns:b\t2 parts, updated 2026-12-02\tBee\n"
    );
}

#[test]
fn a_topic_keeps_its_descendants_and_a_topic_without_a_tree_only_itself() {
    let dir = store(&[
        ("a.md", synthesis("A", "[queue]", "2026-12-02", "")),
        ("b.md", synthesis("B", "[net]", "2026-12-02", "")),
    ]);
    assert_eq!(
        stdout(list_syntheses(dir.path(), Some("cache")))
            .lines()
            .count(),
        1
    );
    assert_eq!(
        stdout(list_syntheses(dir.path(), Some("net")))
            .lines()
            .count(),
        1
    );
    std::fs::remove_file(dir.path().join("topics.yaml")).expect("remove");
    assert_eq!(
        stdout(list_syntheses(dir.path(), Some("queue")))
            .lines()
            .count(),
        1
    );
    assert_eq!(stdout(list_syntheses(dir.path(), Some("cache"))), "");
}

#[test]
fn a_broken_file_is_skipped_with_its_error() {
    let dir = store(&[]);
    assert_eq!(stdout(list_syntheses(dir.path(), None)), "");
    std::fs::write(dir.path().join("syntheses/x.md"), "no frontmatter").expect("write");
    let Outcome::Done {
        stdout,
        stderr,
        code,
    } = list_syntheses(dir.path(), None)
    else {
        panic!("answered");
    };
    assert_eq!((stdout.as_str(), code), ("", 0));
    assert!(stderr.starts_with("mem: skipped "), "{stderr}");
    assert!(
        stderr.ends_with("x.md: ValueError: no YAML frontmatter\n"),
        "{stderr}"
    );
    std::fs::write(
        dir.path().join("syntheses/x.md"),
        "---\ntitle: T\rx: 1\n---\n",
    )
    .expect("write");
    // A lone CR is a YAML line break: `title: T` and `x: 1` are two fields and `topics` is missing.
    let Outcome::Done { stderr, code, .. } = list_syntheses(dir.path(), None) else {
        panic!("answered");
    };
    assert_eq!(code, 0);
    assert!(
        stderr.ends_with("x.md: ValueError: topics must be a list of topic ids\n"),
        "{stderr}"
    );
}

#[test]
fn a_topic_tree_that_cannot_be_read_is_said_and_the_topic_is_only_itself() {
    let dir = store(&[("a.md", synthesis("A", "[queue]", "2026-12-02", ""))]);
    std::fs::write(dir.path().join("topics.yaml"), "a: [\n").expect("topics");
    let Outcome::Done { stdout, stderr, .. } = list_syntheses(dir.path(), Some("queue")) else {
        panic!("answered");
    };
    assert!(stdout.starts_with("s:a\t"), "{stdout}");
    assert!(stderr.contains("listed without the topic tree"), "{stderr}");
}
