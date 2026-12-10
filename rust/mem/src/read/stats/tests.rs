use super::{Report, Request, plan, render, run, shown};
use crate::cli::Step;
use mem_core::config::Env;
use mem_core::notes::{Domain, Summary};
use std::ffi::OsString;
use std::path::Path;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn request(rest: &[&str]) -> Option<Request> {
    match plan(&os(rest), &Env::default())? {
        Step::Run(request) => Some(request),
        Step::Help(_) => None,
    }
}

#[test]
fn only_stats_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "stats"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
    }
}

#[test]
fn the_words_decide_before_any_store_is_read() {
    let asked = request(&[]).expect("the default mode");
    assert!(!asked.orphans && asked.paths.is_empty());
    let asked = request(&["--orphans", "a", "b"]).expect("paths after the flag");
    assert!(asked.orphans && asked.paths == ["a", "b"]);
    assert!(request(&["a", "b", "--orphans"]).is_some());
    for rest in [
        &["a"][..],               // PATH needs --orphans: argparse's usage error
        &["a", "--orphans", "b"], // argparse refuses the second group
        &["--orph"],              // an abbreviation
        &["--orphans=1"],
        &["--bogus"],
        &["--"],
        &["--orphans", "--"],
    ] {
        assert!(plan(&os(rest), &Env::default()).is_none(), "{rest:?}");
    }
    assert!(matches!(
        plan(&os(&["--help"]), &Env::default()),
        Some(Step::Help(_))
    ));
}

#[test]
fn the_environment_decides_before_the_help() {
    for pair in [("MEM_SANDBOX", "1"), ("MEM_REQUIRE_PROTOCOL", "2")] {
        let env = Env::from_pairs([pair]);
        assert!(plan(&os(&["--help"]), &env).is_none(), "{pair:?}");
    }
}

#[test]
fn a_root_prints_as_pathlib_prints_it_or_is_left_to_python() {
    assert_eq!(shown(Path::new("/a/b")), Some("/a/b"));
    assert_eq!(shown(Path::new("store")), Some("store"));
    for odd in ["/a/b/", "./a", "/a//b", "/a/./b", "//a"] {
        assert_eq!(shown(Path::new(odd)), None, "{odd}");
    }
}

fn summary() -> Summary {
    Summary {
        kinds: [2, 1, 0],
        domains: vec![
            Domain {
                kind: "literature",
                name: "ai".into(),
                notes: 2,
            },
            Domain {
                kind: "knowledge",
                name: "ops".into(),
                notes: 1,
            },
        ],
        syntheses: Some((1, 3)),
        orphans: 2,
        topics: 4,
        chars: 1003,
    }
}

#[test]
fn the_lines_stand_in_pythons_order() {
    let report = Report {
        store: "/s",
        source: "--root",
        memory_line: Some("memories: 1 live project, 0 live global (0 dead)".into()),
        summary: summary(),
        script_lines: 900,
        usage_entries: 7,
    };
    assert_eq!(
        render(&report),
        "store: /s (from --root)\n\
         memories: 1 live project, 0 live global (0 dead)\n\
         literature: 2\nknowledge: 1\nresearch: 0\n\
         syntheses: 1 (3 parts)\n\
         literature/ai: 2\nknowledge/ops: 1\n\
         orphans: 2\ntopics: 4\ncharacters: 1003\ntokens: 250\nmem.py lines: 900\nusage log entries: 7\n"
    );
    let bare = Report {
        memory_line: None,
        summary: Summary {
            syntheses: None,
            domains: Vec::new(),
            ..summary()
        },
        ..report
    };
    assert!(!render(&bare).contains("memories:") && !render(&bare).contains("syntheses:"));
}
