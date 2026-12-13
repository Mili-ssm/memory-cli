use super::{parse_line, proposals};

fn line(text: &str) -> Option<(String, usize, bool, String)> {
    let found = parse_line(text).ok().expect("judged");
    found.map(|(name, item)| (name, item.unit, item.add, item.target))
}

#[test]
fn a_proposal_line_has_three_cells_and_two_action_words() {
    assert_eq!(
        line(" facts | 02 | add  ../knowledge/q/n.md "),
        Some(("facts".into(), 2, true, "../knowledge/q/n.md".into()))
    );
    assert_eq!(
        line("facts|1|remove a b"),
        Some(("facts".into(), 1, false, "a b".into()))
    );
    for other in [
        "facts | x | add y",
        "facts | 1 | drop y",
        "facts | 1 | add",
        "facts | 1",
        "facts | | add y",
        "a | 1 | add y | z",
    ] {
        let kept = line(other);
        // a fourth cell belongs to the target (`split("|", 2)`)
        assert_eq!(kept.is_some(), other.ends_with("| z"), "{other}");
    }
}

#[test]
fn a_number_of_another_script_is_left_to_python() {
    assert!(parse_line("facts | \u{b2} | add y").is_err());
    assert!(parse_line("facts | 1234567890123456789012 | add y").is_err());
}

#[test]
fn blank_and_comment_lines_are_skipped_and_the_rest_is_grouped_in_order() {
    let Ok((parts, malformed)) =
        proposals("# c\n\nb | 1 | add x\na | 2 | add y\nbad\nb | 3 | remove z\n")
    else {
        panic!("unported");
    };
    let names: Vec<&str> = parts.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["b", "a"]);
    assert_eq!(parts[0].1.len(), 2);
    assert_eq!(
        malformed,
        ["refused: bad: not `<section> | <unit> | add|remove <target>`"]
    );
}

const SYNTHESIS: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nS.\n\n## One\n\nAlpha fact.\n\nSources: [c](../knowledge/cache/c.md)\n";

/// The write of the group checks that the synthesis is as it was read (`_logged_changes_unchanged`): a file that
/// changes between the read and the write stops the call with Python's refusal, and nothing is kept.
#[test]
fn a_synthesis_changed_since_it_was_read_stops_the_group_and_leaves_no_log() {
    use super::{RefsRequest, change_refs};
    use crate::config::Env;
    use crate::memories::Outcome;
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |rel: &str, text: &str| {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("file");
    };
    write("mem-store.yaml", "{}\n");
    write("topics.yaml", "a: {}\n");
    write("syntheses/s.md", SYNTHESIS);
    write("knowledge/cache/c.md", "---\nclaim: C\n---\n\nB\n");
    let proposals = dir.path().join("proposals.txt");
    std::fs::write(&proposals, "one | 1 | add ../knowledge/cache/c.md\n").expect("proposals");
    let path = dir.path().join("syntheses/s.md");
    // `new_group` runs after the read and before the write: the file changes there
    let group = || {
        std::fs::write(&path, format!("{SYNTHESIS}\nLate.\n")).expect("late edit");
        Some("0".repeat(32))
    };
    let env = Env::from_pairs([("MEM_TEST_CLOCK", "1")]);
    let file = proposals.to_str().expect("utf-8");
    let outcome = change_refs(&RefsRequest {
        env: &env,
        store: Some(dir.path()),
        cwd: None,
        target: "s:s",
        file,
        today: "2026-12-13",
        new_group: &group,
    });
    let Outcome::Done { stderr, code, .. } = outcome else {
        panic!("handed over");
    };
    assert_eq!(
        (stderr.as_str(), code),
        (
            "mem: s.md changed since it was read, so nothing was written: run the command again\n",
            2
        )
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("file"),
        format!("{SYNTHESIS}\nLate.\n")
    );
    assert!(!dir.path().join(".curation-log").exists());
}
