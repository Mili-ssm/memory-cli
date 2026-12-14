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
        ("1", "1"),
        ("+1", "1"),
        ("-1", "-1"),
        ("-0", "0"),
        ("007", "7"),
        ("1_0", "10"),
        (" 1 ", "1"),
        ("\u{663}", "3"),
        ("\u{ff11}\u{ff12}", "12"),
        ("99999999999999999999", "99999999999999999999"),
        (
            "340282366920938463463374607431768211456",
            "340282366920938463463374607431768211456",
        ),
    ] {
        assert_eq!(
            parse(&argv(&["undo", word])),
            Some(Subcommand::Undo {
                number: number.to_owned()
            }),
            "{word}"
        );
    }
    let long = "9".repeat(4001);
    for odd in [
        &["undo"][..],
        &["undo", "x"],
        &["undo", "1__0"],
        &["undo", "1.5"],
        &["undo", "+"],
        &["undo", "1", "2"],
        &["undo", "--1"],
        &["undo", "-1_0"],
        &["undo", "-\u{663}"],
        &["undo", &long],
    ] {
        assert_eq!(parse(&argv(odd)), None, "{odd:?}");
    }
}

#[test]
fn a_value_int_or_float_cannot_read_is_an_argparse_refusal() {
    for refused in [
        &["undo", "x"][..],
        &["undo", "1x"],
        &["undo", "1__0"],
        &["undo", "1.5"],
        &["due", "--minutes", "soon"],
        &["due", "--minutes", "1__0"],
    ] {
        assert!(super::refused_value(&argv(refused)).is_err(), "{refused:?}");
    }
    for other in [
        &["undo", "1"][..],
        &["undo", "1_0"],
        &["undo", "\u{663}"],
        &["undo", "-x"],
        &["log"],
        &["undo", "x", "y"],
        &["due", "--minutes", "1_0"],
        &["due", "--minutes", "\u{663}"],
        &["due", "--minutes", "-x"],
    ] {
        assert!(super::refused_value(&argv(other)).is_ok(), "{other:?}");
    }
}
