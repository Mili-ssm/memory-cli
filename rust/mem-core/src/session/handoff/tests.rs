#[cfg(unix)]
use super::mismatches;
use super::{
    Found, field, has_marker, is_word, names_plan, parse, plan_token, says_none, split_lines,
    unrecorded,
};

#[test]
fn lines_break_where_python_breaks_them() {
    assert_eq!(
        split_lines("a\r\nb\rc\x0bd\u{2028}e\u{85}f\n"),
        ["a", "b", "c", "d", "e", "f"]
    );
    assert_eq!(split_lines("a\n\nb"), ["a", "", "b"]);
    assert_eq!(split_lines(""), Vec::<&str>::new());
}

#[test]
fn the_marker_is_a_short_line_naming_the_handoff() {
    assert!(has_marker("x\n## Handoff\ny"));
    assert!(!has_marker(
        "the handoff block follows this long sentence of text"
    ));
}

#[test]
fn fields_follow_the_last_marker_and_the_first_spelling_wins() {
    let found = parse(
        "HANDOFF\nold: x\nHANDOFF\n- **Task**: do it\ntask: again\nPlan : `p.md`\nnext:  <a b>\nstate:**x**",
    );
    assert_eq!(field(&found, "task"), "do it");
    assert_eq!(field(&found, "plan"), "`p.md`");
    assert_eq!(
        field(&found, "next"),
        "",
        "an echoed placeholder is no field"
    );
    assert_eq!(field(&found, "state"), "x**");
    assert_eq!(parse("task: x"), Found::new());
    // the letters `re.IGNORECASE` equates are fields spelled as given
    let odd = parse("HANDOFF\nta\u{17f}k: x\nstate: z");
    assert_eq!(field(&odd, "task"), "");
    assert_eq!(field(&odd, "ta\u{17f}k"), "x");
}

#[test]
fn unrecorded_items_are_counted_as_python_counts_them() {
    let count = |text: &str| unrecorded(text);
    assert_eq!(count("not yet recorded: a\n- Not Yet Recorded: b"), 2);
    assert_eq!(count("not yet recorded:\n- a\n* b\n\nc\n- d"), 2);
    assert_eq!(count("not yet recorded: none\n- x"), 0);
    assert_eq!(count("not yet recorded: None (all recorded)"), 0);
    assert_eq!(count("not yet recorded: none of the caches"), 1);
    assert_eq!(count("not yet recorded: **nothing.**"), 0);
    assert_eq!(count("not yet recorded: nonex"), 1);
}

#[test]
fn none_needs_a_word_boundary_and_a_class_for_a_non_ascii_neighbour() {
    assert!(says_none("none\u{a0}"));
    assert!(!says_none("none\u{e9}"));
    // a letter of another script is a word character, as Python's `\w` reads it
    assert!(!says_none("none\u{5d0}"));
    assert!(!says_none("nonex"));
}

#[test]
fn a_word_character_is_the_one_of_python_3_12() {
    // a Devanagari vowel sign is alphabetic to Rust but no word character to Python 3.12
    assert!(!is_word(Some('\u{93e}')));
    assert!(is_word(Some('a')));
    assert!(is_word(Some('_')));
    assert!(!is_word(None));
}

#[test]
fn a_plan_token_is_the_first_markdown_name_not_in_a_url() {
    let token = |text: &str| plan_token(text);
    assert_eq!(token("see `docs/p.md`, ok").as_deref(), Some("docs/p.md"));
    assert_eq!(token("a.MD").as_deref(), Some("a.MD"));
    assert_eq!(token("x.mdx"), None);
    assert_eq!(token("x.md_"), None);
    assert_eq!(token("https://h/p.md"), None);
    assert_eq!(token("a.md.md b.md").as_deref(), Some("a.md.md"));
    assert_eq!(token("x.md\u{5d0}"), None);
    assert_eq!(token("x.md\u{93e}").as_deref(), Some("x.md"));
    assert_eq!(token("x.mdz"), None);
    assert!(!names_plan("no plan"));
}

#[cfg(unix)]
const NOTHING: [&str; 0] = [];

#[cfg(unix)]
#[test]
fn a_missing_plan_is_the_one_mismatch() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("real");
    std::fs::create_dir(root.join(".git")).expect("git");
    std::fs::create_dir(root.join("sub")).expect("sub");
    std::fs::write(root.join("here.md"), "x").expect("file");
    let lines = |plan: &str, cwd: &std::path::Path| {
        mismatches(&parse(&format!("HANDOFF\nplan: {plan}")), cwd)
    };
    assert_eq!(lines("here.md", &root.join("sub")), NOTHING);
    assert_eq!(lines("no plan", &root), NOTHING);
    assert_eq!(
        lines("gone.md", &root),
        [
            "The handoff names a plan file that does not exist: gone.md. Find the plan before you continue."
        ]
    );
    assert!(
        lines("/elsewhere/gone.md", &root).is_empty(),
        "outside the project the name itself decides"
    );
    assert_eq!(mismatches(&Vec::new(), &root).len(), 1);
    // Python 3.12 reads the `ValueError` of a NUL as accepted: nothing is reported
    assert_eq!(
        mismatches(&parse("HANDOFF\nplan: a\0.md"), &root),
        Vec::<String>::new()
    );
}
