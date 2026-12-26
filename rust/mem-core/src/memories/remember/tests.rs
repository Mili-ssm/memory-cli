use super::{Call, apply, refusal_before_lock, run as remembered, settle};
use crate::config::Env;
use crate::files;
use crate::memories::load::Parsed;
use crate::memories::{Outcome, Scope};
use std::path::Path;

struct World {
    dir: tempfile::TempDir,
    env: Env,
    project: std::path::PathBuf,
}

fn world() -> World {
    let dir = tempfile::tempdir().expect("a folder");
    let project = dir.path().join("proj");
    std::fs::create_dir(&project).expect("a project");
    let data = dir.path().join("data");
    let config = dir.path().join("config");
    let pairs = [
        ("MEM_PROJECT", project.to_str().expect("utf-8")),
        ("MEM_DATA", data.to_str().expect("utf-8")),
        ("XDG_CONFIG_HOME", config.to_str().expect("utf-8")),
        ("MEM_USAGE_LOG", "0"),
    ];
    World {
        env: Env::from_pairs(pairs),
        project,
        dir,
    }
}

fn call<'a>(env: &'a Env, cwd: &'a Path, kind: &'a str, claim: &'a str) -> Call<'a> {
    Call {
        env,
        sandboxed: false,
        cwd,
        store: None,
        today: "2026-12-06",
        kind,
        claim,
        context: None,
        topic: None,
        reach: None,
        weight: None,
        body_file: None,
        stdin: &|| None,
        force: false,
        owner_approved: false,
        scope: Scope::Project,
        sources: &[],
        origin: None,
        short: None,
        user_read: false,
        outcome: None,
        seen_on: None,
        until: None,
        valid_until: None,
        span: None,
    }
}

/// The outcome with the lines of a link in front of its standard error, as the command prints them.
fn run(call: &Call) -> Outcome {
    let answer = remembered(call);
    match answer.outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Outcome::Done {
            stdout,
            stderr: answer.announced + &stderr,
            code,
        },
        deferred @ Outcome::Defer(_) => deferred,
    }
}

fn done(outcome: Outcome) -> (String, String, i32) {
    match outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => (stdout, stderr, code),
        Outcome::Defer(why) => panic!("deferred: {why:?}"),
    }
}

fn global_world() -> (World, std::path::PathBuf) {
    let world = world();
    let folder = world.dir.path().join("memories");
    (world, folder)
}

#[test]
fn a_global_write_goes_to_the_global_folder_and_makes_the_terms_list() {
    let (world, folder) = global_world();
    let env = Env::from_pairs([
        ("MEM_MEMORIES", folder.to_str().expect("utf-8")),
        (
            "MEM_DATA",
            world.dir.path().join("data").to_str().expect("utf-8"),
        ),
        (
            "XDG_CONFIG_HOME",
            world.dir.path().join("config").to_str().expect("utf-8"),
        ),
        ("MEM_USAGE_LOG", "0"),
    ]);
    let cwd = world.project.clone();
    let mut global = call(&env, &cwd, "lesson", "A global lesson");
    global.scope = Scope::Global;
    global.until = Some("2027-01-01");
    let (out, _, code) = done(run(&global));
    assert_eq!(
        (out.as_str(), code),
        ("m:a-global-lesson\ta-global-lesson.md\n", 0)
    );
    let text = std::fs::read_to_string(folder.join("a-global-lesson.md")).expect("written");
    assert!(
        text.contains("valid_until: '2027-01-01'\nvalid_until_set: manual\n"),
        "{text}"
    );
    let list = world.dir.path().join("config/agent-memory/forbidden-terms");
    assert!(
        std::fs::read_to_string(list)
            .expect("made")
            .starts_with("# Terms that must not")
    );
    assert!(!world.project.join(".memory").exists());
}

#[test]
fn a_term_is_refused_before_any_write_and_a_flagged_global_write_asks_for_a_settle_check() {
    let (world, folder) = global_world();
    let config = world.dir.path().join("config");
    let terms = config.join("agent-memory/forbidden-terms");
    std::fs::create_dir_all(terms.parent().expect("folder")).expect("folder");
    std::fs::write(&terms, "acme\n").expect("list");
    let data = world.dir.path().join("data");
    let base = |extra: &'static [(&'static str, &'static str)]| {
        let mut pairs = vec![
            ("MEM_MEMORIES", folder.to_str().expect("utf-8")),
            // the write lock is under it: without a home, Windows has no state folder
            ("MEM_DATA", data.to_str().expect("utf-8")),
            ("XDG_CONFIG_HOME", config.to_str().expect("utf-8")),
            ("MEM_USAGE_LOG", "0"),
        ];
        pairs.extend_from_slice(extra);
        Env::from_pairs(pairs)
    };
    let cwd = world.project.clone();
    // a hard term is refused as Python words it, with no write
    let env = base(&[]);
    let mut global = call(&env, &cwd, "lesson", "About ACME");
    global.scope = Scope::Global;
    assert!(matches!(run(&global), Outcome::Done { code: 4, .. }));
    assert!(!folder.exists());
    let env = base(&[("MEM_SETTLE_AUTO", "1")]);
    let mut global = call(&env, &cwd, "lesson", "Fine");
    global.scope = Scope::Global;
    let answer = remembered(&global);
    assert!(
        matches!(answer.outcome, Outcome::Done { code: 0, .. }),
        "{:?}",
        answer.outcome
    );
    assert!(answer.settle_check);
}

#[test]
fn an_answer_that_reads_no_record_leaves_the_terms_list_the_state_folder_and_the_lock_uncreated() {
    let (world, folder) = global_world();
    let config = world.dir.path().join("config");
    let data = world.dir.path().join("data");
    let env = |extra: &'static [(&'static str, &'static str)]| {
        let mut pairs = vec![
            ("MEM_MEMORIES", folder.to_str().expect("utf-8")),
            ("MEM_DATA", data.to_str().expect("utf-8")),
            ("XDG_CONFIG_HOME", config.to_str().expect("utf-8")),
            ("MEM_USAGE_LOG", "0"),
        ];
        pairs.extend_from_slice(extra);
        Env::from_pairs(pairs)
    };
    let cwd = world.project.clone();
    let plain = env(&[]);
    let mut bad_date = call(&plain, &cwd, "lesson", "Fine");
    bad_date.scope = Scope::Global;
    bad_date.until = Some("2027-13-45");
    let mut refused = call(&plain, &cwd, "lesson", " ");
    refused.scope = Scope::Global;
    for (case, answer) in [("bad date", run(&bad_date)), ("empty claim", run(&refused))] {
        assert!(matches!(answer, Outcome::Done { code: 2, .. }), "{case}");
    }
    assert!(!config.join("agent-memory").exists());
    assert!(!data.exists(), "no state folder or lock file");
    assert!(!folder.exists());
}

#[test]
fn a_record_from_a_transcript_gets_the_end_its_standing_gives() {
    let world = world();
    let cwd = world.project.clone();
    let sources = ["session s1"];
    let mut one = call(&world.env, &cwd, "lesson", "Seen once");
    (one.origin, one.sources) = (Some("transcript"), &sources);
    done(run(&one));
    let mut light = call(&world.env, &cwd, "lesson", "Seen once, light");
    (light.origin, light.sources, light.weight) = (Some("transcript"), &sources, Some("light"));
    done(run(&light));
    let text =
        |name: &str| std::fs::read_to_string(world.project.join(format!(".memory/{name}.md")));
    // unconfirmed: the `unconfirmed` lifetime from today; established by one session at light weight: no end
    assert!(
        text("seen-once")
            .expect("written")
            .contains("valid_until: '2027-01-05'\n")
    );
    assert!(
        !text("seen-once-light")
            .expect("written")
            .contains("valid_until")
    );
}

#[test]
fn a_transcript_call_with_an_unestablished_end_is_refused_a_held_claim_is_counted_and_a_bad_session_source_is_refused()
 {
    let world = world();
    let cwd = world.project.clone();
    let sources = ["session s1"];
    let mut ended = call(&world.env, &cwd, "lesson", "Ended");
    (ended.origin, ended.sources, ended.until) = (Some("transcript"), &sources, Some("2027-01-01"));
    let (_, err, code) = done(run(&ended));
    assert_eq!(code, 2);
    assert!(err.contains("an end date (--until, --valid-until, --for) is refused"));
    let mut first = call(&world.env, &cwd, "lesson", "Held");
    (first.origin, first.sources) = (Some("transcript"), &sources);
    done(run(&first));
    // the same session again: counted already, answered natively with exit 3
    let (out, err, code) = done(run(&first));
    assert_eq!(code, 3);
    assert!(out.ends_with("\talready counted\n") && err.contains("is already counted for m:"));
    let bad = ["session s1 project zz"];
    let mut refused = call(&world.env, &cwd, "lesson", "Bad source");
    (refused.origin, refused.sources) = (Some("transcript"), &bad);
    let (_, err, code) = done(run(&refused));
    assert_eq!(code, 2);
    assert!(err.contains("is not a session entry"));
    assert!(!world.project.join(".memory/bad-source.md").exists());
}

#[test]
fn the_end_flags_choose_the_end_and_its_mark_and_two_of_them_are_refused_before_any_write() {
    let world = world();
    let cwd = world.project.clone();
    let written = |name: &str| {
        std::fs::read_to_string(world.project.join(format!(".memory/{name}.md"))).expect("written")
    };
    let mut span = call(&world.env, &cwd, "lesson", "By span");
    span.span = Some("3d");
    done(run(&span));
    assert!(written("by-span").contains("valid_until: '2026-12-09'\nvalid_until_set: manual\n"));
    let mut none = call(&world.env, &cwd, "lesson", "By none");
    none.span = Some("none");
    done(run(&none));
    let text = written("by-none");
    assert!(text.contains("valid_until_set: manual\n") && !text.contains("valid_until:"));
    let mut default = call(&world.env, &cwd, "state", "By default");
    default.span = Some("default");
    done(run(&default));
    let text = written("by-default");
    assert!(text.contains("valid_until: '2027-01-05'\n") && !text.contains("valid_until_set"));
    let mut valid = call(&world.env, &cwd, "lesson", "By valid until");
    valid.valid_until = Some("2027-01-01");
    done(run(&valid));
    assert!(
        written("by-valid-until").contains("valid_until: '2027-01-01'\nvalid_until_set: manual\n")
    );
    for (until, valid_until, span, text) in [
        (
            Some("2027-01-01"),
            Some("2027-01-02"),
            None,
            "--until and --valid-until are one flag: give only one",
        ),
        (
            Some("2027-01-01"),
            None,
            Some("3d"),
            "--until and --for cannot be used together",
        ),
        (
            None,
            Some("2027-01-01"),
            Some("none"),
            "--valid-until and --for cannot be used together",
        ),
    ] {
        let mut both = call(&world.env, &cwd, "lesson", "Refused ends");
        (both.until, both.valid_until, both.span) = (until, valid_until, span);
        let (out, err, code) = done(run(&both));
        assert_eq!(
            (out.as_str(), err.as_str(), code),
            ("", &*format!("mem: {text}\n"), 2)
        );
    }
    assert!(!world.project.join(".memory/refused-ends.md").exists());
}

#[test]
fn a_transcript_call_with_any_end_flag_is_refused_until_its_sessions_establish_it() {
    let world = world();
    let cwd = world.project.clone();
    let sources = ["session s1"];
    for (valid_until, span) in [(Some("2027-01-01"), None), (None, Some("default"))] {
        let mut ended = call(&world.env, &cwd, "lesson", "Ended");
        (ended.origin, ended.sources) = (Some("transcript"), &sources);
        (ended.valid_until, ended.span) = (valid_until, span);
        let (_, err, code) = done(run(&ended));
        assert_eq!(code, 2);
        assert!(err.contains("is refused: the life of a record from a transcript is 30 days"));
    }
}

fn record(world: &World, name: &str, claim: &str) {
    let folder = world.project.join(".memory");
    std::fs::create_dir_all(&folder).expect("a folder");
    let text = format!(
        "---\nkind: lesson\nclaim: {claim}\ncreated: 2026-12-01\nobserved: 1\nstatus: active\n---\n"
    );
    std::fs::write(folder.join(format!("{name}.md")), text).expect("a record");
}

#[test]
fn a_remember_parses_each_record_once() {
    let world = world();
    for name in ["a", "b", "c"] {
        record(&world, name, &format!("Claim {name}."));
    }
    let cwd = world.project.clone();

    let (_, _, code) = done(run(&call(&world.env, &cwd, "lesson", "Something new")));

    assert_eq!(code, 0);
    assert_eq!(files::parsed::below(&world.project), 3);
}

#[test]
fn a_record_that_changes_before_the_lock_is_judged_by_its_new_text() {
    let world = world();
    record(&world, "a", "Something else");
    let cwd = world.project.clone();
    let asked = call(&world.env, &cwd, "lesson", "Something new");
    let plan = settle(&asked).expect("a plan");
    let mut parsed = Parsed::default();
    assert_eq!(refusal_before_lock(&asked, &plan, &mut parsed), None);
    // another writer, between the two reads
    record(&world, "a", "Something new");

    let (_, stderr, code) = done(apply(&asked, &plan, &mut parsed, &mut false).expect("an answer"));

    assert_eq!(code, 3);
    assert!(stderr.starts_with("m:a\tSomething new"), "{stderr}");
}
