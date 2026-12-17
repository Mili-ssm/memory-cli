use super::*;
use crate::py;

fn paths(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn paths_are_split_stripped_and_filtered() {
    assert_eq!(split_paths(" a , b,, c/d "), paths(&["a", "b", "c/d"]));
    assert_eq!(split_paths(" , "), Vec::<String>::new());
}

fn python(message: &str) -> Result<Vec<String>, Refusal> {
    Err(Refusal::Python(message.to_owned()))
}

#[test]
fn a_path_python_refuses_is_refused_in_its_words() {
    let all = |_: &str| Ok(true);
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
        let words = format!(
            "invalid path {}: relative, `/`-separated, no `,` or `|`, not in .memory/",
            py::repr::repr(bad)
        );
        assert_eq!(covered("t", &paths(&[bad]), &all), python(&words), "{bad}");
    }
    assert_eq!(
        covered("t", &[], &all),
        python("a part must cover at least one path")
    );
    assert_eq!(
        covered("t", &paths(&["a"]), &|_| Ok(false)),
        python("the path 'a' does not exist in t")
    );
    assert_eq!(
        covered("t", &paths(&["a"]), &|_| Err("odd")),
        Err(Refusal::Unjudged("odd"))
    );
    assert_eq!(
        covered("t", &paths(&["a", ".", "a", "memory/x", "a/.memory"]), &all),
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
    for (heading, body, words) in [
        (
            "#x",
            "t",
            "the heading must not start with `#`: the tool writes the `## `",
        ),
        ("---", "t", "the heading has no letters or digits"),
        ("   ", "t", "the heading has no letters or digits"),
        ("h", "", "the text is empty"),
        (
            "h",
            "## inner",
            "the text contains a `## ` heading: a part is one heading and its text",
        ),
        (
            "h",
            "```\nopen",
            "the text leaves a code fence open: close it",
        ),
        (
            "h",
            "Covers: a | updated 2026-12-08 at no-commit",
            "the text contains a stamp line: the tool writes the stamp",
        ),
    ] {
        assert_eq!(
            clean_part(heading, body).err(),
            Some(Refusal::Python(words.to_owned())),
            "{heading:?} {body:?}"
        );
    }
    assert_eq!(clean_part("é", "t").expect("accent").handle, "e");
    // Python drops what NFKD leaves outside ASCII: Han and emoji give no handle, the others fold.
    for (heading, handle) in [
        ("日本語", ""),
        ("😀 x", "x"),
        ("e\u{301}", "e"),
        ("\u{131}", ""),
        ("\u{130}", "i"),
        ("\u{df}", ""),
        ("\u{fb01}x", "fix"),
        ("\u{ff21}\u{ff22}\u{ff23}\u{ff11}", "abc1"),
    ] {
        match clean_part(heading, "t") {
            Ok(part) => assert_eq!(part.handle, handle, "{heading:?}"),
            Err(refusal) => {
                assert_eq!(handle, "", "{heading:?}");
                assert_eq!(
                    refusal,
                    Refusal::Python("the heading has no letters or digits".to_owned())
                );
            }
        }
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
        "plans.md",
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
        "plans.md",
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
fn a_file_python_refuses_is_refused_in_its_words() {
    let good = fresh("plans", &built(None), "2026-12-01").expect("fresh");
    let block = built(None);
    let titleless = "no valid frontmatter with a title";
    let again = "\n## part\n\ntext\n\nCovers: a | updated 2026-12-08 at no-commit\n";
    for (text, words) in [
        (
            good.replace("title: Plans\n", "title: 3\n"),
            titleless.to_owned(),
        ),
        (good.replace("title: Plans\n", ""), titleless.to_owned()),
        ("no frontmatter\n".to_owned(), titleless.to_owned()),
        (
            good.replace("Covers: a, b | updated 2026-12-08 at no-commit", "no stamp"),
            "the part `Part` (line 7) does not end with a stamp".to_owned(),
        ),
        (
            format!("{good}{again}"),
            "the heading `part` (line 13) has an empty or repeated handle".to_owned(),
        ),
    ] {
        assert_eq!(
            merged("plans.md", &text, "part", &block, "2026-12-08").err(),
            Some(Refusal::Python(format!("plans.md: {words}"))),
            "{text:?}"
        );
    }
}

#[test]
fn a_heading_without_a_handle_is_refused_as_python_refuses_it() {
    let good = fresh("plans", &built(None), "2026-12-01").expect("fresh");
    let block = built(None);
    let text =
        format!("{good}\n## 日本語\n\ntext\n\nCovers: a | updated 2026-12-08 at no-commit\n");
    assert_eq!(
        merged("plans.md", &text, "part", &block, "2026-12-08").err(),
        Some(Refusal::Python(
            "plans.md: the heading `日本語` (line 13) has an empty or repeated handle".to_owned()
        )),
        "{text:?}"
    );
}
