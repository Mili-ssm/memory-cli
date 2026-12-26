use super::{naming_problem, prefix_problem, windows_device};
use crate::yaml::Value;

fn authors(names: &[&str]) -> Value {
    Value::List(names.iter().map(|n| Value::Str((*n).to_owned())).collect())
}

#[test]
fn a_stem_must_fit_the_pattern_of_its_kind() {
    assert_eq!(naming_problem("knowledge", "retry-it"), None);
    assert_eq!(
        naming_problem("knowledge", "Bad"),
        Some("invalid name 'Bad.md': rename to lowercase-words-with-hyphens.md, starting with a letter".to_owned())
    );
    assert_eq!(naming_problem("literature", "2020-ada-notes"), None);
    assert_eq!(
        naming_problem("literature", "ada-notes"),
        Some("invalid name 'ada-notes.md': rename to year-firstauthor-slug.md".to_owned())
    );
}

#[test]
fn a_knowledge_stem_may_not_read_as_an_instruction_or_run_long() {
    assert!(naming_problem("knowledge", "use-a-token").is_some_and(|m| m.contains("instruction")));
    let long = ["abcdefghi"; 9].join("-");
    assert!(
        naming_problem("knowledge", &long).is_some_and(|m| m.contains("too long (89 characters)"))
    );
    assert_eq!(naming_problem("literature", "2020-use-it"), None);
}

#[test]
fn a_literature_name_keeps_its_prefix() {
    let ada = authors(&["Ada Lovelace"]);
    let lovelace = authors(&["Lovelace"]);
    let check = |old: &str, new: &str, authors: Option<&Value>| {
        prefix_problem(old, new, authors).expect("judged")
    };
    assert_eq!(
        check("2020-lovelace-notes", "2020-lovelace-more", Some(&lovelace)),
        None
    );
    assert_eq!(
        check(
            "2020-lovelace-notes",
            "2021-lovelace-notes",
            Some(&lovelace)
        ),
        Some("the name must keep the prefix 2020-lovelace-".to_owned())
    );
    assert_eq!(
        check(
            "2020-lovelace-notes",
            "2020-lovelace-lovelace-x",
            Some(&lovelace)
        ),
        Some("the name repeats the author or the year after the prefix".to_owned())
    );
    assert_eq!(
        check(
            "2020-lovelace-notes",
            "2020-lovelace-2020-x",
            Some(&lovelace)
        ),
        Some("the name repeats the author or the year after the prefix".to_owned())
    );
    // an author that is not in the name: the first token stands for it
    assert_eq!(
        check("2020-lovelace-notes", "2020-lovelace-x", Some(&ada)),
        None
    );
    assert_eq!(check("2020-lovelace-notes", "2020-lovelace-x", None), None);
}

#[test]
fn an_author_that_spans_tokens_is_kept_whole() {
    let org = authors(&["ethereumorg"]);
    assert_eq!(
        prefix_problem("2019-ethereum-org-guide", "2019-ethereum-guide", Some(&org))
            .expect("judged"),
        Some("the name must keep the prefix 2019-ethereum-org-".to_owned())
    );
}

#[test]
fn an_accented_author_is_judged_and_a_name_without_a_prefix_is_not() {
    let accent = authors(&["Ådá Løv"]); // NFKD does not split the ø: it is dropped
    assert_eq!(
        prefix_problem("2020-ada-lv-notes", "2020-ada-x", Some(&accent)).expect("judged"),
        Some("the name must keep the prefix 2020-ada-lv-".to_owned())
    );
    assert!(prefix_problem("2020", "2020-ada-x", None).is_err());
}

#[test]
fn windows_reads_some_stems_as_devices() {
    for stem in ["con", "NUL", "com1", "lpt9", "Aux", "prn"] {
        assert!(windows_device(stem), "{stem}");
    }
    for stem in ["console", "com0", "com10", "lpt", "con-x", "a"] {
        assert!(!windows_device(stem), "{stem}");
    }
}
