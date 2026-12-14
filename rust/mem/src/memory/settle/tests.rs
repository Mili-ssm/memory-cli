use super::parse;
use crate::cli::argv;
use mem_core::session::settle::Subcommand;

#[test]
fn only_the_spellings_of_python_in_full_are_native() {
    assert_eq!(parse(&argv(&["log"])), Some(Subcommand::Log { all: false }));
    assert_eq!(
        parse(&argv(&["log", "--all"])),
        Some(Subcommand::Log { all: true })
    );
    assert_eq!(
        parse(&argv(&["due", "--minutes", "1_0"])),
        Some(Subcommand::Due { minutes: 10.0 })
    );
    assert_eq!(
        parse(&argv(&["pending"])),
        Some(Subcommand::Pending { json: false })
    );
    assert_eq!(
        parse(&argv(&["pending", "--json"])),
        Some(Subcommand::Pending { json: true })
    );
    assert_eq!(
        parse(&argv(&["apply", "--verdicts", "v.json"])),
        Some(Subcommand::Apply { verdicts: "v.json" })
    );
    assert_eq!(
        parse(&argv(&["due", "--minutes", "-1"])),
        Some(Subcommand::Due { minutes: -1.0 })
    );
    for odd in [
        &["log", "--al"][..],
        &["apply"],
        &["apply", "--verdicts"],
        &["apply", "--verdicts", "-v.json"],
        &["apply", "--verdicts=v.json"],
        &["apply", "--verdict", "v.json"],
        &["apply", "v.json"],
        &["apply", "--verdicts", "v.json", "--json"],
        &["log", "--all=1"],
        &["log", "--help"],
        &["due"],
        &["due", "--minutes"],
        &["due", "--minutes=5"],
        &["due", "--minutes", "x"],
        &["due", "--min", "5"],
        &["pending", "--js"],
        &["pending", "--json=1"],
        &["pending", "--json", "--json"],
        &["pending", "--help"],
        &["pend"],
        &[],
    ] {
        assert_eq!(parse(&argv(odd)), None, "{odd:?}");
    }
}

#[test]
fn undo_reads_its_number_as_int_does() {
    for (word, number) in [
        ("1", 1),
        ("+1", 1),
        ("-1", -1),
        ("007", 7),
        ("99999999999999999999", 99_999_999_999_999_999_999),
    ] {
        assert_eq!(
            parse(&argv(&["undo", word])),
            Some(Subcommand::Undo { number }),
            "{word}"
        );
    }
    for odd in [
        &["undo"][..],
        &["undo", "x"],
        &["undo", "1_0"],
        &["undo", "1.5"],
        &["undo", "+"],
        &["undo", "1", "2"],
        &["undo", "--1"],
        &["undo", "340282366920938463463374607431768211456"],
    ] {
        assert_eq!(parse(&argv(odd)), None, "{odd:?}");
    }
}

#[test]
fn undo_of_a_word_of_letters_is_an_argparse_refusal() {
    assert!(super::refused_number(&argv(&["undo", "x"])).is_err());
    for other in [
        &["undo", "1"][..],
        &["undo", "1x"],
        &["log"],
        &["undo", "x", "y"],
    ] {
        assert!(super::refused_number(&argv(other)).is_ok(), "{other:?}");
    }
}
