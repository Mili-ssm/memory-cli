use super::{parse_line, proposals};

fn line(text: &str) -> Option<(String, usize, bool, String)> {
    match parse_line(text) {
        Ok(found) => found.map(|(name, item)| (name, item.unit, item.add, item.target)),
        Err(_) => panic!("unported"),
    }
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
