use super::{TopicsRequest, field_range, replace_topics};
use crate::config::Env;
use crate::memories::Outcome;

const TEXT: &str = "---\ntitle: T\ntopics:\n- queue\n- net\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nx\n";

fn store(other: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("mem-store.yaml"), "{}\n").expect("marker");
    std::fs::write(
        dir.path().join("topics.yaml"),
        "cache: {}\nqueue: {}\nnet: {}\nvault: {}\n",
    )
    .expect("topics");
    std::fs::create_dir(dir.path().join("syntheses")).expect("folder");
    std::fs::write(dir.path().join("syntheses/a.md"), TEXT).expect("a");
    std::fs::write(dir.path().join("syntheses/b.md"), other).expect("b");
    dir
}

fn run(dir: &tempfile::TempDir, target: &str, topics: &str) -> (String, String, i32) {
    let env = Env::from_pairs([("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "2026-12-09")]);
    let outcome = replace_topics(&TopicsRequest {
        env: &env,
        store: Some(dir.path()),
        cwd: None,
        target,
        topics,
        today: "2026-12-09",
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

#[test]
fn the_field_is_replaced_as_a_flow_list_and_the_day_bumped() {
    let dir = store(&TEXT.replace("topics:\n- queue\n- net", "topics: [loose]"));
    let (out, err, code) = run(&dir, "s:a", " cache , cache,vault,, ");
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("s:a\ttopics cache, vault\n", "", 0)
    );
    let text = std::fs::read_to_string(dir.path().join("syntheses/a.md")).expect("read");
    assert_eq!(
        text,
        "---\ntitle: T\ntopics: [cache, vault]\ncreated: '2026-12-01'\nupdated: '2026-12-09'\n---\n\n## Summary\n\nx\n"
    );
    let log = std::fs::read_to_string(dir.path().join("syntheses/.curation-log")).expect("log");
    assert!(log.contains("\"action\": \"topics\"") && log.contains("\"handle\": \"a\""));
}

#[test]
fn refusals_have_pythons_words_and_write_nothing() {
    let dir = store(&TEXT.replace("- queue\n- net", "- vault"));
    for (target, topics, message) in [
        ("s:none", "cache", "no synthesis named s:none"),
        ("s:a#x", "cache", "topics takes s:<handle>"),
        ("s:a", " , ", "at least one topic is required"),
        (
            "s:a",
            "cache,zzz",
            "unknown topic 'zzz': use an id from topics.yaml or add it there",
        ),
        ("s:a", "cache,vault", "s:b already covers the topic vault"),
    ] {
        let (out, err, code) = run(&dir, target, topics);
        assert_eq!(
            (out.as_str(), err.as_str(), code),
            ("", &*format!("mem: {message}\n"), 2)
        );
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("syntheses/a.md")).expect("read"),
        TEXT
    );
    assert!(!dir.path().join("syntheses/.curation-log").exists());
}

#[test]
fn the_lines_of_the_field_are_the_first_and_those_that_continue_it() {
    let lines = ["title: T", "topics:", "- a", "  - b", "x: 1", "topics: [z]"];
    assert_eq!(field_range(&lines), Some((1, 4)));
    assert_eq!(field_range(&["title: T"]), None);
}
