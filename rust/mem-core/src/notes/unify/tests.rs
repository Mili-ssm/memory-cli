use super::{Request, decide, write_and_report};
use crate::config::Env;
use crate::memories::Outcome;
use crate::notes::test_support::{files_below, write_store};

fn note(claim: &str) -> String {
    format!(
        "---\nclaim: {claim}\ntopics: [a]\nconfidence: high\nupdated: '2026-12-01'\n---\n\nbody\n"
    )
}

#[test]
fn a_second_file_that_cannot_be_written_leaves_every_file_as_it_was() {
    let dir = tempfile::tempdir().expect("dir");
    write_store(
        dir.path(),
        &[
            ("knowledge/a/keep.md", &note("keep")),
            ("knowledge/a/other.md", &note("other")),
        ],
    );
    let env = Env::default();
    let group = || Some("g".to_owned());
    let call = Request {
        env: &env,
        store: Some(dir.path()),
        cwd: None,
        keep: "keep",
        others: &["other"],
        body_file: "-",
        stdin: &|| None,
        drop: false,
        approved: false,
        today: "2026-12-24",
        new_group: &group,
    };
    let Ok(plan) = decide(&call, dir.path(), "\nunified\n") else {
        panic!("a plan");
    };
    // a folder stands where the second file was
    let second = plan.edits[1].0.clone();
    std::fs::remove_file(&second).expect("remove");
    std::fs::create_dir_all(second.join("inside")).expect("folder");
    let before = files_below(dir.path());

    let Outcome::Done { stderr, code, .. } = write_and_report(&call, &plan) else {
        panic!("an answer");
    };

    assert_eq!(code, 1);
    assert!(stderr.contains("other.md"), "{stderr}");
    assert!(stderr.ends_with("; nothing was written\n"), "{stderr}");
    assert_eq!(files_below(dir.path()), before);
}
