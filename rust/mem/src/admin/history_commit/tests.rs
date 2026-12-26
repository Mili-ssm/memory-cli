use super::{Asked, Call, Hook, finish, parse, run};
use crate::cli::argv;
use mem_core::config::Env;
use mem_core::memories::Deferral;
use mem_core::store_history::commit::{IN_PROGRESS_TEXT, Report};

fn manual(text: &str) -> Call<'_> {
    Call::Commit(Asked { text, hook: None })
}

fn session<'a>(text: &'a str, point: &'static str, detached: bool) -> Call<'a> {
    Call::Commit(Asked {
        text,
        hook: Some(Hook { point, detached }),
    })
}

#[test]
fn merge_file_is_not_a_commit_line_this_parser_failed_to_read() {
    // `history merge-file` must hand over with no reason of this parser's: its own command gives the true one
    for words in [
        argv(&["history", "merge-file", "a", "b", "c", "d"]),
        argv(&["history", "merge-file"]),
        argv(&["history", "merge-file", "--bogus"]),
    ] {
        assert_eq!(run(&words), Err(Deferral::bare()), "{words:?}");
    }
}

#[test]
fn only_commit_with_an_optional_message_is_native() {
    assert_eq!(parse(&argv(&["commit"])), Some(manual("")));
    assert_eq!(
        parse(&argv(&["commit", "-m", "text"])),
        Some(manual("text"))
    );
    assert_eq!(parse(&argv(&["commit", "-m", ""])), Some(manual("")));
    // the text glued to `-m`, a listing flag before `commit`, and `--point` or `--detached` without `--hook`
    // (argparse reads them and ignores them) are read as argparse reads them
    for (words, text) in [
        (&["commit", "-mtext"][..], "text"),
        (&["commit", "-m=text"], "text"),
        (&["commit", "-m-x"], "-x"),
        (&["commit", "-mfoo bar"], "foo bar"),
        (&["-n", "3", "commit", "-m", "x"], "x"),
        (&["-n", "-1", "commit"], ""),
        (&["commit", "--point", "end"], ""),
        (&["commit", "--detached"], ""),
        (&["commit", "-m", "x", "--point", "end"], "x"),
        (&["commit", "-m", "a", "-mb"], "b"),
        (&["-n", "3", "-n", "4", "commit"], ""),
        (&["-n3", "commit"], ""),
    ] {
        assert_eq!(parse(&argv(words)), Some(manual(text)), "{words:?}");
    }
    for other in [
        argv(&["log"]),
        argv(&["commit", "-m"]),
        argv(&["commit", "-m", "-x"]),
        argv(&["commit", "-m="]),
        argv(&["commit", "--message", "x"]),
        argv(&["commit", "--point", "middle"]),
        argv(&["commit", "-n", "3"]),
        argv(&["commit", "extra"]),
    ] {
        assert_eq!(parse(&other), None, "{other:?}");
    }
}

#[test]
fn the_listing_reads_its_count_as_int_does() {
    assert_eq!(parse(&argv(&[])), Some(Call::Log(10)));
    for (words, count) in [
        (&["-n", "2"][..], 2),
        (&["-n", "+3"], 3),
        (&["-n", "-1"], -1),
        (&["-n", "007"], 7),
        (&["-n=5"], 5),
        (&["-n", " 1_0 "], 10),
        (&["-n", "99999999999999999999"], i64::MAX),
    ] {
        assert_eq!(parse(&argv(words)), Some(Call::Log(count)), "{words:?}");
    }
    for other in [
        &["-n"][..],
        &["-n", "x"],
        &["-n", "2", "extra"],
        &["-n", "2", "init"],
    ] {
        assert_eq!(parse(&argv(other)), None, "{other:?}");
    }
}

#[test]
fn the_session_hook_form_is_native_in_its_exact_spelling() {
    assert_eq!(
        parse(&argv(&["commit", "--hook"])),
        Some(session("", "end", false))
    );
    assert_eq!(
        parse(&argv(&[
            "commit",
            "--hook",
            "--detached",
            "--point",
            "start"
        ])),
        Some(session("", "start", true))
    );
    assert_eq!(
        parse(&argv(&["commit", "--point", "start", "-m", "x", "--hook"])),
        Some(session("x", "start", false))
    );
    assert_eq!(
        parse(&argv(&[
            "commit", "--hook", "--hook", "--point", "end", "--point", "start"
        ])),
        Some(session("", "start", false))
    );
    for other in [
        argv(&["commit", "--hook", "--point", "middle"]),
        argv(&["commit", "--hook", "--point"]),
        argv(&["commit", "--hook", "--point=start"]),
        argv(&["commit", "--hook", "--detach"]),
    ] {
        assert_eq!(parse(&other), None, "{other:?}");
    }
}

fn outcome(report: &Report) -> (String, String, i32) {
    let env = Env::from_pairs([("MEM_USAGE_LOG", "0")]);
    finish(std::path::Path::new("/nonexistent"), &env, report, None)
}

#[test]
fn a_clean_commit_prints_its_id_and_the_held_files() {
    let report = Report {
        commit: Some("abc1234".to_owned()),
        held: vec!["b.md".to_owned()],
        ..Report::default()
    };
    assert_eq!(
        outcome(&report),
        ("abc1234\n".to_owned(), "held back: b.md\n".to_owned(), 0)
    );
}

#[test]
fn nothing_to_commit_is_said_and_a_failure_hides_the_held_files() {
    assert_eq!(
        outcome(&Report::default()),
        ("nothing to commit\n".to_owned(), String::new(), 0)
    );
    let failed = Report {
        held: vec!["b.md".to_owned()],
        warnings: vec!["held-back list: x".to_owned()],
        error: Some(IN_PROGRESS_TEXT.to_owned()),
        ..Report::default()
    };
    assert_eq!(
        outcome(&failed),
        (
            "nothing to commit\n".to_owned(),
            format!("mem: history: held-back list: x\nmem: history: {IN_PROGRESS_TEXT}\n"),
            1
        )
    );
}

fn with_push(report: &Report, push: &str) -> (String, String, i32) {
    let env = Env::from_pairs([("MEM_USAGE_LOG", "0")]);
    finish(
        std::path::Path::new("/nonexistent"),
        &env,
        report,
        Some(push),
    )
}

#[test]
fn a_failed_push_is_one_word_after_the_commit_and_never_fails_it() {
    let report = Report {
        commit: Some("abc1234".to_owned()),
        held: vec!["b.md".to_owned()],
        ..Report::default()
    };
    assert_eq!(
        with_push(&report, "network"),
        (
            "abc1234\n".to_owned(),
            "mem: history: push network\nheld back: b.md\n".to_owned(),
            0
        )
    );
}

#[test]
fn a_push_is_said_after_the_failure_and_before_the_held_files() {
    let report = Report {
        commit: Some("abc1234".to_owned()),
        held: vec!["b.md".to_owned()],
        warnings: vec!["held-back list: x".to_owned()],
        ..Report::default()
    };
    assert_eq!(
        with_push(&report, "pushed").1,
        "mem: history: held-back list: x\nmem: history: pushed\nheld back: b.md\n"
    );
    let failed = Report {
        error: Some("git add failed: x".to_owned()),
        ..Report::default()
    };
    assert_eq!(
        with_push(&failed, "pushed"),
        (
            "nothing to commit\n".to_owned(),
            "mem: history: git add failed: x\nmem: history: pushed\n".to_owned(),
            1
        )
    );
}

#[test]
fn init_takes_no_folder_or_one_word_that_is_no_option() {
    assert_eq!(parse(&argv(&["init"])), Some(Call::Init(None)));
    assert_eq!(
        parse(&argv(&["init", "../store"])),
        Some(Call::Init(Some("../store")))
    );
    assert_eq!(parse(&argv(&["init", ""])), Some(Call::Init(None)));
    assert_eq!(
        parse(&argv(&["init", "~/store"])),
        Some(Call::Init(Some("~/store")))
    );
    for other in [&["init", "-x"][..], &["init", "a", "b"], &["ini"]] {
        assert_eq!(parse(&argv(other)), None, "{other:?}");
    }
}
