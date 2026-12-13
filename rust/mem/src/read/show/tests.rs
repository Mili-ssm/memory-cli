use super::{command, contiguous, note_shaped, plan, split_args};
use crate::cli::Step;
use crate::cli::argv;

#[test]
fn only_show_and_read_with_an_exact_root_are_taken() {
    let ok = argv(&["show", "a.md"]);
    assert_eq!(split_args(&ok), Some((None, &ok[1..])));
    let with_root = argv(&["--root", "/s", "read", "a"]);
    assert_eq!(split_args(&with_root), Some((Some("/s"), &with_root[3..])));
    let joined = argv(&["--root=/s", "show", "a"]);
    assert_eq!(split_args(&joined), Some((Some("/s"), &joined[2..])));
    for other in [
        &["find", "x"][..],
        &["--ro", "/s", "show", "a"],
        &["--root", "-x", "show", "a"],
        &["--root", "/s"],
        &[],
        &["-h"],
    ] {
        assert_eq!(split_args(&argv(other)), None, "{other:?}");
    }
}

#[test]
fn the_options_parse_as_argparse_defines_them() {
    let m = command()
        .try_get_matches_from([
            "mem show",
            "a",
            "b",
            "--sec",
            "X",
            "--section=Y",
            "--out",
            "--ranges",
        ])
        .unwrap();
    assert_eq!(m.get_many::<String>("paths").unwrap().count(), 2);
    assert_eq!(m.get_many::<String>("section").unwrap().count(), 2);
    assert!(m.get_flag("outline") && m.get_flag("ranges") && !m.get_flag("all"));
    assert!(command().try_get_matches_from(["mem show"]).is_err());
    assert!(
        command()
            .try_get_matches_from(["mem show", "a", "--nope"])
            .is_err()
    );
}

#[test]
fn positionals_split_by_an_option_are_not_contiguous() {
    let parse = |args: &[&str]| {
        let words = std::iter::once("mem show").chain(args.iter().copied());
        command().try_get_matches_from(words).unwrap()
    };
    assert!(contiguous(&parse(&["a", "b", "--outline"]), "paths"));
    assert!(contiguous(&parse(&["--section", "X", "a", "b"]), "paths"));
    assert!(!contiguous(&parse(&["a", "--outline", "b"]), "paths"));
    assert!(!contiguous(&parse(&["a", "--section", "X", "b"]), "paths"));
}

#[test]
fn a_call_that_only_python_prints_is_left_to_it_before_any_store_is_read() {
    let planned = |rest: &[&str]| plan(&argv(rest));
    // a path after an option is argparse's
    assert!(planned(&["a.md", "--section", "X", "b"]).is_none());
    match planned(&["a", "b", "--outline", "--ranges"]) {
        Some(Step::Run(request)) => {
            assert_eq!(request.paths, ["a", "b"]);
            assert!(request.mode.outline && request.mode.ranges);
        }
        _ => panic!("paths then options are native"),
    }
    assert!(matches!(planned(&["--help"]), Some(Step::Help(_))));
    for rest in [&["a", "--"][..], &["--bogus", "a"], &[]] {
        assert!(planned(rest).is_none(), "{rest:?}");
    }
    // the options Python refuses or words itself are decided after the parse, where the store is known
    match planned(&["m:x", "p:y", "--project", "p", "--ranges"]) {
        Some(Step::Run(request)) => {
            assert_eq!(request.project.as_deref(), Some("p"));
            assert!(request.mode.ranges && !request.mode.outline);
        }
        _ => panic!("--project and --ranges are read, not left to Python"),
    }
    assert!(matches!(planned(&["m:x"]), Some(Step::Run(_))));
    assert!(matches!(planned(&["s:x#y"]), Some(Step::Run(_))));
}

#[test]
fn a_path_shape_names_a_note_without_the_store() {
    assert!(note_shaped("a/b") && note_shaped("x.md"));
    assert!(!note_shaped("x.MD") && !note_shaped("handle"));
}
