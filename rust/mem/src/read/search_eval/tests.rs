use super::{Request, plan};
use crate::cli::argv;

#[test]
fn the_minimum_is_a_number_in_the_canonical_spelling() {
    assert_eq!(plan(&argv(&[])), Some(Request { min: None }));
    assert_eq!(
        plan(&argv(&["--min", "0.5"])),
        Some(Request { min: Some(0.5) })
    );
    assert_eq!(
        plan(&argv(&["--min", ".5"])),
        Some(Request { min: Some(0.5) })
    );
    assert_eq!(
        plan(&argv(&["--min", "-1"])),
        Some(Request { min: Some(-1.0) })
    );
    assert_eq!(
        plan(&argv(&["--min", "1"])),
        Some(Request { min: Some(1.0) })
    );
    for value in ["inf", "NaN", "1e-1"] {
        assert!(plan(&argv(&["--min", value])).is_some(), "{value}");
    }
}

#[test]
fn what_argparse_words_is_left_to_it() {
    for rest in [
        &["--help"][..],
        &["-h"],
        &["--"],
        &["extra"],
        &["--min"],
        &["--min=0.5"],
        &["--mi", "0.5"],
        &["--min", "-1e0"],
        &["--min", "-5."],
        &["--min", "1_0"],
        &["--min", " 1"],
        &["--min", "."],
        &["--min", "1.2.3"],
        &["--min", "0.5", "--min", "0.6"],
    ] {
        assert!(plan(&argv(rest)).is_none(), "{rest:?}");
    }
}
