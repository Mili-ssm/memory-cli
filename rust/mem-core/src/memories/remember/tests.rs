use super::{Call, run};
use crate::config::Env;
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
    }
}

fn done(outcome: Outcome) -> (String, String, i32) {
    match outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => (stdout, stderr, code),
        Outcome::Defer(why) => panic!("deferred: {why}"),
    }
}

#[test]
fn a_memory_is_written_named_after_its_claim_and_a_state_gets_its_end() {
    let world = world();
    let cwd = world.project.clone();
    let (out, err, code) = done(run(&call(
        &world.env,
        &cwd,
        "state",
        "  A  state: of things ",
    )));
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        ("m:a-state-of-things\t.memory/a-state-of-things.md\n", "", 0)
    );
    let text = std::fs::read_to_string(world.project.join(".memory/a-state-of-things.md"))
        .expect("written");
    assert_eq!(
        text,
        "---\nkind: state\nclaim: 'A state: of things'\ncreated: '2026-12-06'\nobserved: 1\nstatus: active\nvalid_until: '2027-01-05'\n---\n"
    );
}

#[test]
fn the_same_claim_is_refused_unless_forced_and_a_taken_name_gets_a_number() {
    let world = world();
    let cwd = world.project.clone();
    done(run(&call(&world.env, &cwd, "lesson", "Twice")));
    let (out, err, code) = done(run(&call(&world.env, &cwd, "lesson", "twice!")));
    assert_eq!((out.as_str(), code), ("", 3));
    assert!(err.starts_with("m:twice\tTwice\nmem: a memory with the same claim exists"));
    let mut forced = call(&world.env, &cwd, "lesson", "Twice");
    forced.force = true;
    let (out, _, code) = done(run(&forced));
    assert_eq!((out.as_str(), code), ("m:twice-2\t.memory/twice-2.md\n", 0));
}

#[test]
fn what_python_refuses_before_writing_is_refused_the_same_way() {
    let world = world();
    let cwd = world.project.clone();
    let (_, err, code) = done(run(&call(&world.env, &cwd, "lesson", " \t ")));
    assert_eq!((err.as_str(), code), ("mem: the claim is empty.\n", 2));
    let (_, err, code) = done(run(&call(&world.env, &cwd, "finding", "A finding")));
    assert_eq!(
        (err.as_str(), code),
        ("mem: a finding needs at least one --source.\n", 2)
    );
    let mut topic = call(&world.env, &cwd, "lesson", "x");
    topic.topic = Some("other");
    let (_, _, code) = done(run(&topic));
    assert_eq!(code, 2);
    assert!(!world.project.join(".memory").exists());
}

#[test]
fn what_the_port_cannot_answer_is_deferred_before_any_write() {
    let world = world();
    let cwd = world.project.clone();
    for (kind, claim) in [
        ("lesson", "password = hunter2hunter2"),
        ("lesson", "Armenian \u{561}\u{562}"),
        ("nope", "x"),
    ] {
        assert!(
            matches!(run(&call(&world.env, &cwd, kind, claim)), Outcome::Defer(_)),
            "{claim}"
        );
    }
    let mut body = call(&world.env, &cwd, "lesson", "x");
    body.body_file = Some("missing.md");
    assert!(matches!(run(&body), Outcome::Defer(_)));
    assert!(!world.project.join(".memory").exists());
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
fn a_global_write_that_may_start_a_settle_run_or_holds_a_term_is_deferred_before_any_write() {
    let (world, folder) = global_world();
    let config = world.dir.path().join("config");
    let terms = config.join("agent-memory/forbidden-terms");
    std::fs::create_dir_all(terms.parent().expect("folder")).expect("folder");
    std::fs::write(&terms, "acme\n").expect("list");
    let base = |extra: &'static [(&'static str, &'static str)]| {
        let mut pairs = vec![
            ("MEM_MEMORIES", folder.to_str().expect("utf-8")),
            ("XDG_CONFIG_HOME", config.to_str().expect("utf-8")),
            ("MEM_USAGE_LOG", "0"),
        ];
        pairs.extend_from_slice(extra);
        Env::from_pairs(pairs)
    };
    let cwd = world.project.clone();
    for (env, claim) in [
        (base(&[("MEM_SETTLE_AUTO", "1")]), "Fine"),
        (base(&[]), "About ACME"),
    ] {
        let mut global = call(&env, &cwd, "lesson", claim);
        global.scope = Scope::Global;
        assert!(matches!(run(&global), Outcome::Defer(_)), "{claim}");
    }
    assert!(!folder.exists());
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
    let settle = env(&[("MEM_SETTLE_AUTO", "1")]);
    let plain = env(&[]);
    let mut flagged = call(&settle, &cwd, "lesson", "Fine");
    flagged.scope = Scope::Global;
    let mut transcript = call(&plain, &cwd, "lesson", "Fine");
    transcript.scope = Scope::Global;
    transcript.origin = Some("transcript");
    transcript.until = Some("2027-01-01");
    let mut bad_date = call(&plain, &cwd, "lesson", "Fine");
    bad_date.scope = Scope::Global;
    bad_date.until = Some("2027-13-45");
    let mut refused = call(&plain, &cwd, "lesson", " ");
    refused.scope = Scope::Global;
    for (case, answer) in [
        ("settle flag", run(&flagged)),
        ("transcript", run(&transcript)),
        ("bad date", run(&bad_date)),
        ("empty claim", run(&refused)),
    ] {
        let deferred = matches!(answer, Outcome::Defer(_));
        assert_eq!(deferred, case != "empty claim", "{case}");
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
fn a_transcript_call_with_an_end_or_a_held_claim_defers_and_a_bad_session_source_is_refused() {
    let world = world();
    let cwd = world.project.clone();
    let sources = ["session s1"];
    let mut ended = call(&world.env, &cwd, "lesson", "Ended");
    (ended.origin, ended.sources, ended.until) = (Some("transcript"), &sources, Some("2027-01-01"));
    assert!(matches!(run(&ended), Outcome::Defer(_)));
    let mut first = call(&world.env, &cwd, "lesson", "Held");
    (first.origin, first.sources) = (Some("transcript"), &sources);
    done(run(&first));
    assert!(matches!(run(&first), Outcome::Defer(_)));
    let bad = ["session s1 project zz"];
    let mut refused = call(&world.env, &cwd, "lesson", "Bad source");
    (refused.origin, refused.sources) = (Some("transcript"), &bad);
    let (_, err, code) = done(run(&refused));
    assert_eq!(code, 2);
    assert!(err.contains("is not a session entry"));
    assert!(!world.project.join(".memory/bad-source.md").exists());
}
