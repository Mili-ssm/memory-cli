use super::{Merge, merge_texts};
use crate::memories::Scope;
use crate::yaml::{self, Profile, Value};

/// A memory file with the usual frontmatter, then `extra` lines, then `body`.
fn doc(extra: &str, body: &str) -> String {
    format!(
        "---\nkind: lesson\nclaim: Retries need keys.\nobserved: 1\nstatus: active\n{extra}---\n{body}"
    )
}

fn with(extra: &str) -> String {
    doc(extra, "Body.\n")
}

fn merged(base: Option<&str>, ours: &str, theirs: &str) -> String {
    match merge_texts(base, ours, theirs, Scope::Project) {
        Merge::Merged(text) => text,
        other => panic!("expected a merge, got {other:?}"),
    }
}

fn conflict(base: Option<&str>, ours: &str, theirs: &str) -> bool {
    merge_texts(base, ours, theirs, Scope::Project) == Merge::Conflict
}

/// The frontmatter value of `key` in a merged text.
fn field(text: &str, key: &str) -> Option<Value> {
    let head = crate::frontmatter::split(text)?.head();
    let Value::Map(pairs) = yaml::load(&head, Profile::Safe).ok()? else {
        return None;
    };
    pairs
        .into_iter()
        .find_map(|(k, v)| (k == Value::Str(key.into())).then_some(v))
}

fn int(text: &str, key: &str) -> Option<String> {
    match field(text, key)? {
        Value::Int(digits) => Some(digits),
        _ => None,
    }
}

fn strings(text: &str, key: &str) -> Vec<String> {
    match field(text, key) {
        Some(Value::List(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::Str(s) => s,
                other => panic!("not text: {other:?}"),
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn day(text: &str, key: &str) -> Option<String> {
    match field(text, key)? {
        Value::Str(s) | Value::Date(s) => Some(s),
        _ => None,
    }
}

fn observed(n: u32) -> String {
    doc("", "Body.\n").replace("observed: 1", &format!("observed: {n}"))
}

#[test]
fn observed_adds_both_increments_and_without_a_base_takes_the_larger() {
    let out = merged(Some(&observed(1)), &observed(2), &observed(2));
    assert_eq!(int(&out, "observed").as_deref(), Some("2"));
    let (ours, theirs) = (observed(2), observed(2).replace("Body.", "Body. More"));
    let out = merged(Some(&observed(1)), &ours, &theirs);
    assert_eq!(int(&out, "observed").as_deref(), Some("3"));
    let out = merged(None, &observed(2), &observed(5));
    assert_eq!(int(&out, "observed").as_deref(), Some("5"));
}

#[test]
fn a_counter_below_its_base_is_a_conflict() {
    assert!(conflict(Some(&observed(3)), &observed(2), &observed(4)));
}

#[test]
fn lists_keep_ours_then_theirs_new_entries_and_drop_what_a_side_removed() {
    let base = with("sources:\n- a\n- b\n");
    let ours = with("sources:\n- a\n- b\n- c\n");
    let theirs = with("sources:\n- b\n- d\n");
    let out = merged(Some(&base), &ours, &theirs);
    assert_eq!(strings(&out, "sources"), ["b", "c", "d"]);
    let out = merged(None, &with("sources:\n- a\n"), &with("sources:\n- b\n"));
    assert_eq!(strings(&out, "sources"), ["a", "b"]);
}

#[test]
fn versions_are_sorted_by_date_and_the_log_keeps_the_earlier_day() {
    let base = with("versions:\n- 2026-11-02 Old.\n");
    let ours = with("versions:\n- 2026-11-02 Old.\n- 2026-11-20 Ours.\n");
    let theirs = with("versions:\n- 2026-11-02 Old.\n- 2026-11-10 Theirs.\n");
    let out = merged(Some(&base), &ours, &theirs);
    assert_eq!(
        strings(&out, "versions"),
        ["2026-11-02 Old.", "2026-11-10 Theirs.", "2026-11-20 Ours."]
    );
    let ours =
        with("observed: 2\nlog:\n- 2026-11-05 session a worked\n").replace("observed: 1\n", "");
    let theirs = with("log:\n- 2026-11-03 session a worked\n- 2026-11-04 session b failed\n")
        .replace("observed: 1\n", "observed: 2\n");
    let out = merged(Some(&with("")), &ours, &theirs);
    assert_eq!(
        strings(&out, "log"),
        ["2026-11-03 session a worked", "2026-11-04 session b failed"]
    );
}

#[test]
fn dates_take_the_earlier_created_and_the_later_of_the_rest() {
    let out = merged(
        None,
        &with("created: '2026-11-05'\nreleased: '2026-11-01'\n"),
        &with("created: '2026-11-02'\nreleased: '2026-11-02'\n"),
    );
    assert_eq!(day(&out, "created").as_deref(), Some("2026-11-02"));
    assert_eq!(day(&out, "released").as_deref(), Some("2026-11-02"));
    let out = merged(
        Some(&with("")),
        &with("reviewed: '2026-11-05'\n"),
        &observed(2),
    );
    assert_eq!(day(&out, "reviewed").as_deref(), Some("2026-11-05"));
}

#[test]
fn valid_until_follows_the_side_that_changed_it() {
    let base = with("valid_until: '2026-12-01'\n");
    let ours = with("valid_until: '2026-12-20'\n");
    let theirs = with("valid_until: '2026-12-01'\n").replace("observed: 1", "observed: 2");
    assert_eq!(
        day(&merged(Some(&base), &ours, &theirs), "valid_until").as_deref(),
        Some("2026-12-20")
    );
    // both changed it: the later; one cleared it and one extended it: no end date
    let out = merged(
        Some(&base),
        &with("valid_until: '2026-12-10'\n"),
        &with("valid_until: '2026-12-30'\n"),
    );
    assert_eq!(day(&out, "valid_until").as_deref(), Some("2026-12-30"));
    let out = merged(Some(&base), &with(""), &with("valid_until: '2026-12-30'\n"));
    assert_eq!(field(&out, "valid_until"), None);
}

#[test]
fn a_status_left_active_wins_only_when_the_other_side_equals_the_base() {
    let base = with("");
    let gone = base.replace("status: active", "status: superseded");
    assert_eq!(merged(Some(&base), &gone, &base), gone);
    assert_eq!(merged(Some(&base), &base, &gone), gone);
    assert!(conflict(Some(&base), &gone, &doc("", "Edited.\n")));
    assert!(conflict(Some(&base), &gone, &with("sources:\n- x\n")));
}

#[test]
fn a_scalar_changed_on_both_sides_is_a_conflict_and_on_one_side_wins() {
    let base = with("context: a\n");
    assert!(conflict(
        Some(&base),
        &with("context: b\n"),
        &with("context: c\n")
    ));
    let out = merged(
        Some(&base),
        &with("context: b\n"),
        &base.replace("observed: 1", "observed: 2"),
    );
    assert_eq!(field(&out, "context"), Some(Value::Str("b".into())));
}

#[test]
fn bodies_that_both_grew_keep_both_additions_ours_first() {
    let out = merged(
        Some(&doc("", "Base.\n")),
        &doc("", "Base.\nOurs.\n"),
        &doc("", "Base.\nTheirs.\n"),
    );
    assert!(out.ends_with("---\nBase.\nOurs.\nTheirs.\n"));
    // without a base two different bodies are a conflict
    assert!(conflict(None, &doc("", "A.\n"), &doc("", "B.\n")));
    // theirs holds ours' addition already
    let out = merged(
        Some(&doc("", "Base.\n")),
        &doc("", "Base.\nA.\n"),
        &doc("", "Base.\nA.\nB.\n"),
    );
    assert!(out.ends_with("---\nBase.\nA.\nB.\n"));
}

#[test]
fn a_manual_end_date_beats_an_unmarked_one() {
    let base = with("valid_until: '2026-12-01'\n");
    let ours = with("valid_until: '2026-12-05'\nvalid_until_set: manual\n");
    let theirs = with("valid_until: '2026-12-30'\n");
    let out = merged(Some(&base), &ours, &theirs);
    assert_eq!(day(&out, "valid_until").as_deref(), Some("2026-12-05"));
    assert_eq!(
        field(&out, "valid_until_set"),
        Some(Value::Str("manual".into()))
    );
}

#[test]
fn an_unreadable_side_or_crlf_is_a_conflict_and_equal_sides_need_no_parse() {
    assert!(conflict(
        Some(&with("")),
        &with("sources:\n- x\n"),
        "no frontmatter\n"
    ));
    let crlf = with("sources:\n- x\n").replace('\n', "\r\n");
    assert!(conflict(Some(&with("")), &crlf, &with("sources:\n- y\n")));
    assert_eq!(merged(None, "same\n", "same\n"), "same\n");
}

#[test]
fn a_record_the_union_establishes_loses_its_end_date() {
    let base = "---\nkind: lesson\nclaim: C\nobserved: 1\nstatus: active\norigin: transcript\nweight: light\nvalid_until: '2026-12-01'\nsources:\n- session a\n---\n";
    let ours = base.replace("- session a\n", "- session a\n- session b\n");
    let theirs = base.replace("- session a\n", "- session a\n- session c\n");
    let out = merged(Some(base), &ours, &theirs);
    assert_eq!(field(&out, "valid_until"), None);
    // a manual end date stays
    let manual = base.replace(
        "valid_until: '2026-12-01'\n",
        "valid_until: '2026-12-01'\nvalid_until_set: manual\n",
    );
    let out = merged(
        Some(&manual),
        &manual.replace("- session a\n", "- session a\n- session b\n"),
        &manual.replace("- session a\n", "- session a\n- session c\n"),
    );
    assert_eq!(day(&out, "valid_until").as_deref(), Some("2026-12-01"));
}

#[test]
fn what_this_port_does_not_answer_as_python_is_unsupported() {
    let huge = observed(1).replace("observed: 1", &format!("observed: {}", "9".repeat(60)));
    assert!(matches!(
        merge_texts(Some(&observed(1)), &huge, &observed(2), Scope::Project),
        Merge::Unsupported(_)
    ));
    let odd = with("1: x\n");
    assert!(matches!(
        merge_texts(
            Some(&with("")),
            &odd,
            &with("sources:\n- a\n"),
            Scope::Project
        ),
        Merge::Unsupported(_)
    ));
}

#[test]
fn a_tag_pyyaml_builds_is_unsupported_not_a_conflict() {
    for extra in ["note: !!binary aGk=\n", "tags: !!set {a: null}\n"] {
        assert!(
            matches!(
                merge_texts(Some(&with("")), &with(extra), &observed(2), Scope::Project),
                Merge::Unsupported(_)
            ),
            "{extra}"
        );
    }
    // a tag PyYAML refuses too stays a conflict
    assert!(conflict(
        Some(&with("")),
        &with("x: !nope 1\n"),
        &observed(2)
    ));
}

#[test]
fn a_date_under_an_unknown_key_stays_a_date() {
    let out = merged(Some(&with("")), &with("foo: 2026-01-01\n"), &observed(2));
    assert!(out.contains("foo: 2026-01-01\n"), "{out}");
}
