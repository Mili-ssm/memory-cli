use super::*;

fn paths(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn paths_are_split_stripped_and_filtered() {
    assert_eq!(split_paths(" a , b,, c/d "), paths(&["a", "b", "c/d"]));
    assert_eq!(split_paths(" , "), Vec::<String>::new());
}

#[test]
fn a_path_python_refuses_is_refused() {
    let all = |_: &str| true;
    for bad in [
        "/abs",
        "a//b",
        "../x",
        "a/../b",
        "a|b",
        "a\\b",
        ".memory",
        "./.memory/x",
        ".memory/a",
    ] {
        assert!(covered(&paths(&[bad]), &all).is_err(), "{bad}");
    }
    assert!(covered(&[], &all).is_err());
    assert!(covered(&paths(&["a"]), &|_| false).is_err());
    assert_eq!(
        covered(&paths(&["a", ".", "a", "memory/x", "a/.memory"]), &all),
        Ok(paths(&["a", ".", "memory/x", "a/.memory"]))
    );
}

#[test]
fn a_stamp_is_recognised_as_python_parses_it() {
    assert!(is_stamp(
        "Covers: a, b | updated 2026-12-08 at 0123456789ab"
    ));
    assert!(is_stamp("Covers: a | updated 2024-02-29 at no-commit"));
    for other in [
        "Covers: a | updated 2026-02-29 at no-commit",
        "Covers: a | updated 2026-12-08 at 0123456789a",
        "Covers: a | updated 2026-12-08 at 0123456789AB",
        "Covers:  | updated 2026-12-08 at no-commit",
        "Covers: a|b | updated 2026-12-08 at no-commit",
        "covers: a | updated 2026-12-08 at no-commit",
        "Covers: a | updated 2026-12-08 at no-commit ",
    ] {
        assert!(!is_stamp(other), "{other}");
    }
}

#[test]
fn a_part_is_cleaned_or_refused() {
    let part = clean_part("  My   Part ", "\n\ntext\r\nmore\n\n").expect("clean");
    assert_eq!(
        (part.heading.as_str(), part.handle.as_str()),
        ("My Part", "my-part")
    );
    assert_eq!(part.body, "text\nmore");
    for (heading, body) in [
        ("#x", "t"),
        ("---", "t"),
        ("é", "t"),
        ("h", ""),
        ("h", "## inner"),
        ("h", "```\nopen"),
        ("h", "Covers: a | updated 2026-12-08 at no-commit"),
    ] {
        assert!(clean_part(heading, body).is_err(), "{heading:?} {body:?}");
    }
    assert!(clean_part("h", "```\n## in code\n```").is_ok());
}

fn built(commit: Option<&str>) -> Vec<String> {
    let part = clean_part("Part", "text").expect("clean");
    block(&part, &paths(&["a", "b"]), "2026-12-08", commit)
}

#[test]
fn a_new_file_has_the_frontmatter_python_dumps() {
    let text = fresh("plans", &built(None), "2026-12-08").expect("fresh");
    assert_eq!(
        text,
        "---\ntitle: Plans\ncreated: '2026-12-08'\nupdated: '2026-12-08'\n---\n\n## Part\n\ntext\n\nCovers: a, b | updated 2026-12-08 at no-commit\n"
    );
    assert!(fresh("plans", &built(None), "tomorrow").is_err());
}

#[test]
fn a_part_is_added_or_replaced_in_place() {
    let first = fresh("plans", &built(None), "2026-12-01").expect("fresh");
    let other = clean_part("Other", "more").expect("clean");
    let added = merged(
        &first,
        "other",
        &block(&other, &paths(&["c"]), "2026-12-08", Some("0123456789ab")),
        "2026-12-08",
    )
    .expect("added");
    assert!(added.contains("updated: '2026-12-08'\n---"));
    assert!(
        added.ends_with("## Other\n\nmore\n\nCovers: c | updated 2026-12-08 at 0123456789ab\n")
    );
    let part = clean_part("Part", "new text").expect("clean");
    let replaced = merged(
        &added,
        "part",
        &block(&part, &paths(&["a"]), "2026-12-09", None),
        "2026-12-09",
    )
    .expect("replaced");
    assert_eq!(
        replaced,
        "---\ntitle: Plans\ncreated: '2026-12-01'\nupdated: '2026-12-09'\n---\n\n## Part\n\nnew text\n\nCovers: a | updated 2026-12-09 at no-commit\n\n## Other\n\nmore\n\nCovers: c | updated 2026-12-08 at 0123456789ab\n"
    );
}

#[test]
fn a_file_python_refuses_or_reads_differently_is_refused() {
    let good = fresh("plans", &built(None), "2026-12-01").expect("fresh");
    let block = built(None);
    for text in [
        good.replace('\n', "\r\n"),
        good.replace("title: Plans\n", "title: 3\n"),
        good.replace("title: Plans\n", ""),
        good.replace("Covers: a, b | updated 2026-12-08 at no-commit", "no stamp"),
        format!("{good}\n## Part\n\ntext\n\nCovers: a | updated 2026-12-08 at no-commit\n"),
        "no frontmatter\n".to_owned(),
    ] {
        assert!(
            merged(&text, "part", &block, "2026-12-08").is_err(),
            "{text:?}"
        );
    }
}
