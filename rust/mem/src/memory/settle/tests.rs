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
        &["due", "--minutes", "-1"],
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
