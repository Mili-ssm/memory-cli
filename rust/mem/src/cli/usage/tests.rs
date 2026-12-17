use super::*;
use std::ffi::OsString;

fn line(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

fn error(words: &[&str]) -> (String, String) {
    match said(&line(words)) {
        Some(Said::Error { path, message }) => (path, message),
        Some(Said::Help { path }) => panic!("help of {path}"),
        None => panic!("argparse accepts {words:?}"),
    }
}

#[test]
fn a_missing_required_word_names_it_under_the_usage_of_its_command() {
    let (path, message) = error(&["related"]);
    assert_eq!(path, "related");
    assert_eq!(message, "the following arguments are required: PATH");
    let text = usage(&path).unwrap();
    assert!(
        text.starts_with("usage: mem related [-h] [--limit LIMIT]"),
        "{text}"
    );
    assert!(text.trim_end().ends_with("PATH"), "{text}");
}

#[test]
fn a_stray_word_is_reported_by_the_root_parser() {
    let (path, message) = error(&["related", "a", "b"]);
    assert_eq!(
        (path.as_str(), message.as_str()),
        ("", "unrecognized arguments: b")
    );
    assert!(usage("").unwrap().contains("{check,index,find,"));
}

#[test]
fn an_unknown_command_word_is_an_invalid_choice_even_when_it_abbreviates_one() {
    let (path, message) = error(&["merg", "x"]);
    assert_eq!(path, "");
    assert!(message.starts_with("argument command: invalid choice: 'merg' (choose from 'check'"));
}

#[test]
fn a_missing_subcommand_is_required_unless_the_parser_allows_none() {
    assert_eq!(
        error(&["projects"]),
        (
            "projects".to_owned(),
            "the following arguments are required: projects_command".to_owned()
        )
    );
    assert!(said(&line(&["history"])).is_none());
}

#[test]
fn an_option_that_needs_a_value_and_a_bad_value_are_refused() {
    assert_eq!(
        error(&["related", "x", "--limit"]).1,
        "argument --limit: expected one argument"
    );
    assert_eq!(
        error(&["related", "x", "--limit", "abc"]).1,
        "argument --limit: invalid _limit value: 'abc'"
    );
    assert!(
        error(&["related", "x", "--detail", "bogus"])
            .1
            .starts_with("argument --detail: invalid choice: 'bogus'")
    );
    assert!(
        error(&["related", "x", "--unknown"])
            .1
            .contains("unrecognized arguments: --unknown")
    );
}

#[test]
fn help_lists_every_option_of_the_command_and_wins_over_a_later_error() {
    let Some(Said::Help { path }) = said(&line(&["related", "x", "--help", "--bogus"])) else {
        panic!("no help");
    };
    let text = help(words(&path).unwrap(), &path);
    for name in [
        "-h, --help",
        "--limit LIMIT",
        "--detail",
        "--superseded",
        "--unlinked-mentions",
        "PATH",
    ] {
        assert!(text.contains(name), "{name} missing in {text}");
    }
}

#[test]
fn a_line_argparse_accepts_is_left_to_python() {
    assert!(said(&line(&["related", "x", "--limit", "3"])).is_none());
    assert!(said(&line(&["related", "x", "--limit=3"])).is_none());
}

#[test]
fn the_root_help_is_answered_and_a_hook_never_is() {
    for flag in ["-h", "--help"] {
        let Some(Said::Help { path }) = said(&line(&[flag])) else {
            panic!("no help for {flag}");
        };
        let text = help(words(&path).unwrap(), &path);
        assert!(
            text.contains("--root ROOT") && text.contains("{check,"),
            "{text}"
        );
    }
    // the launcher runs `mem hook` before the parser: its lines are Python's, never usage text
    assert!(said(&line(&["hook"])).is_none());
    assert!(said(&line(&["hook", "bogus", "--host", "other"])).is_none());
}
