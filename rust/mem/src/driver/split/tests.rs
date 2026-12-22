//! The steps of a run over a fake `mem` and a fake session, on a temporary store: the cases of
//! `tests/commands/test_split_auto.py` that are the driver's own decisions.

use super::SplitResult;
use super::run::{Run, dict};
use super::run_locked::attempt;
use crate::driver::Step;
use crate::driver::env::Package;
use crate::driver::mem_child::Done;
use mem_core::headless;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::split_auto::{DECLINED_FILE, INTENT_FILE, Intent, digest_of};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

const GROUP: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";
const COST: f64 = 0.02;
const ONE: &str = "synthesis split candidates\n  s:parent#part child 5 notes\n";

#[derive(Clone, Copy, PartialEq)]
enum Apply {
    Commits,
    Fails,
    /// A commit whose exit code was lost.
    CommitsAndFails,
    /// Commits and leaves a folder where the intent file was, so that its removal fails.
    CommitsAndBlocksIntent,
}

/// What a session answers, from the digest in its prompt.
#[derive(Clone, Copy)]
enum Say {
    Editor,
    Verdict(&'static str),
    OtherDigest,
    /// The same answer with another cost, `None` for no cost report.
    Spent(&'static Say, Option<f64>),
}

struct World {
    dir: tempfile::TempDir,
    listing: String,
    expected: &'static str,
    original: String,
    conflicts: &'static str,
    preview: i32,
    apply: Apply,
    pending: bool,
    recover: i32,
    /// `--recover` completes the apply of the intent: the receipt appears with it.
    recover_commits: bool,
    calls: RefCell<Vec<Vec<String>>>,
    sessions: RefCell<Vec<Vec<String>>>,
    says: RefCell<VecDeque<Say>>,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        let notes = dir.path().join("store/knowledge/test");
        fs::create_dir_all(&notes).expect("notes");
        fs::write(
            notes.join("n0.md"),
            "---\ntopics: [child]\nclaim: Claim 0\n---\n\nNote.\n",
        )
        .expect("a note");
        Self {
            dir,
            listing: ONE.to_owned(),
            expected: "snapshot-1",
            original: "Original text.".to_owned(),
            conflicts: "[]",
            preview: 0,
            apply: Apply::Commits,
            pending: false,
            recover: 0,
            recover_commits: false,
            calls: RefCell::default(),
            sessions: RefCell::default(),
            says: RefCell::default(),
        }
    }

    fn store(&self) -> PathBuf {
        self.dir.path().join("store")
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn intent(&self) -> PathBuf {
        self.folder().join(INTENT_FILE)
    }

    fn receipt(&self, group: &str, state: &str) {
        let folder = self.store().join(".split-history");
        fs::create_dir_all(&folder).expect("history");
        fs::write(
            folder.join(format!("{group}.json")),
            format!("{{\"state\": \"{state}\"}}"),
        )
        .expect("a receipt");
    }

    fn leave_intent(&self) {
        fs::create_dir_all(self.folder()).expect("state");
        let intent = Intent {
            group: GROUP.to_owned(),
            part: "s:parent#part".to_owned(),
            topic: "child".to_owned(),
            digest: "x".to_owned(),
        };
        fs::write(self.intent(), intent.text()).expect("an intent");
    }

    fn answer(&self, args: &[&str]) -> Done {
        self.calls
            .borrow_mut()
            .push(args.iter().map(|a| (*a).to_owned()).collect());
        let done = |code, stdout: String| Done {
            code,
            stdout,
            stderr: if code == 0 {
                String::new()
            } else {
                "boom".to_owned()
            },
        };
        match args.get(2).copied() {
            _ if args[0] == "curate" => done(0, self.listing.clone()),
            Some("--candidate") => {
                let info = format!(
                    "{{\"original\": {}, \"destination\": \"d\", \"moves\": [\"knowledge/test/n0.md\"], \
                     \"conflicts\": {}, \"proposal\": {{\"part\": \"s:parent#part\", \"topic\": \"child\", \
                     \"expected\": \"{}\"}}}}",
                    dumps_with(
                        &PyValue::Str(self.original.clone()),
                        Mode::Ascii,
                        Layout::default()
                    ),
                    self.conflicts,
                    self.expected
                );
                done(0, info)
            }
            Some("--preview") => done(self.preview, String::new()),
            Some("--status") => done(0, format!("{{\"pending\": {}}}", self.pending)),
            Some("--recover") => {
                assert!(
                    self.sessions.borrow().is_empty(),
                    "a session before --recover"
                );
                if self.recover_commits {
                    self.receipt(GROUP, "applied");
                }
                done(self.recover, String::new())
            }
            Some("--apply") => {
                let group = args[5];
                if self.apply != Apply::Fails {
                    self.receipt(group, "applied");
                }
                if self.apply == Apply::CommitsAndBlocksIntent {
                    fs::remove_file(self.intent()).expect("the intent");
                    fs::create_dir(self.intent()).expect("a folder in its place");
                }
                let code = i32::from(matches!(self.apply, Apply::Fails | Apply::CommitsAndFails));
                done(code, String::new())
            }
            other => panic!("unexpected mem call {other:?}"),
        }
    }

    fn reply(cmd: &[String], say: Say, cost: Option<f64>) -> String {
        let prompt = &cmd[2];
        let digest = prompt
            .split_once("\"digest\": \"")
            .map_or("", |(_, rest)| &rest[..64]);
        let pairs = |items: &[(&str, &str)]| {
            dict(
                items
                    .iter()
                    .map(|(k, v)| (*k, PyValue::Str((*v).to_owned())))
                    .collect(),
            )
        };
        let answer = match say {
            Say::Editor => pairs(&[
                ("parent_text", "Stays."),
                ("child_heading", "Details"),
                ("child_text", "Moves."),
            ]),
            Say::Verdict(verdict) => pairs(&[("digest", digest), ("verdict", verdict)]),
            Say::OtherDigest => pairs(&[("digest", &"0".repeat(64)), ("verdict", "approve")]),
            Say::Spent(inner, spent) => return Self::reply(cmd, *inner, spent),
        };
        let answer = dumps_with(&answer, Mode::Ascii, Layout::default());
        let mut event = vec![
            ("type", PyValue::Str("result".to_owned())),
            ("is_error", PyValue::Bool(false)),
            ("result", PyValue::Str(answer)),
            ("modelUsage", PyValue::Dict(Vec::new())),
        ];
        if let Some(cost) = cost {
            event.push(("total_cost_usd", PyValue::Float(cost)));
        }
        dumps_with(&dict(event), Mode::Ascii, Layout::default())
    }

    /// One attempt with `says` queued for the sessions.
    fn run(&self, says: &[Say]) -> SplitResult {
        *self.says.borrow_mut() = says.iter().copied().collect();
        self.calls.borrow_mut().clear();
        self.sessions.borrow_mut().clear();
        let store = self.store();
        let mem = |args: &[&str]| -> Step<Done> { Ok(self.answer(args)) };
        let session = |cmd: &[String], _: &Path, _: &Path| {
            self.sessions.borrow_mut().push(cmd.to_vec());
            let say = self.says.borrow_mut().pop_front().expect("a queued answer");
            let raw = Self::reply(cmd, say, Some(COST));
            Ok(headless::parse(&raw).expect("a stream"))
        };
        let package = Package::Absent;
        let mut run = Run::new(
            &store,
            self.folder(),
            "claude",
            1.0,
            &package,
            &mem,
            &session,
        )
        .expect("a run");
        attempt(&mut run).expect("no interrupt");
        run.result
    }

    fn called(&self, what: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|call| call.iter().any(|arg| arg == what))
            .count()
    }
}

const GOOD: [Say; 2] = [Say::Editor, Say::Verdict("approve")];

fn failed(result: &SplitResult, words: &str) -> bool {
    result.failures.iter().any(|line| line.contains(words))
}

#[test]
fn a_valid_proposal_is_previewed_approved_and_applied_once() {
    let world = World::new();
    let result = world.run(&GOOD);
    assert_eq!(result.failures, Vec::<String>::new());
    let group = result.group.expect("a group");
    assert_eq!(group.len(), 32);
    assert_eq!(
        result.undo,
        Some(format!("mem synthesis split --undo {group}"))
    );
    assert!((result.cost - 2.0 * COST).abs() < 1e-9 && result.cost_known);
    assert_eq!(world.called("--apply"), 1);
    assert!(!world.intent().exists());
    let sessions = world.sessions.borrow();
    let flag = |cmd: &[String], name: &str| {
        let at = cmd.iter().position(|a| a == name).expect("the flag");
        cmd[at + 1].clone()
    };
    let models: Vec<String> = sessions.iter().map(|c| flag(c, "--model")).collect();
    assert_eq!(models, ["sonnet", "haiku"]);
    assert!(sessions.iter().all(|c| flag(c, "--tools").is_empty()));
}

#[test]
fn an_answer_that_does_not_approve_this_digest_applies_nothing() {
    let abstain = World::new();
    let result = abstain.run(&[Say::Editor, Say::Verdict("abstain")]);
    assert!(result.declined && result.failures.is_empty() && result.group.is_none());
    assert_eq!(abstain.called("--apply"), 0);

    let other = World::new();
    let result = other.run(&[Say::Editor, Say::OtherDigest]);
    assert!(!result.declined && failed(&result, "names another proposal"));
    assert_eq!(other.called("--apply"), 0);
}

#[test]
fn a_declined_snapshot_is_not_paid_for_again_until_it_changes() {
    for refused_by_preview in [false, true] {
        let mut world = World::new();
        world.preview = i32::from(refused_by_preview);
        let first = world.run(&[Say::Editor, Say::Verdict("abstain")]);
        assert!(first.declined);
        assert_eq!(failed(&first, "preview refused"), refused_by_preview);
        let again = world.run(&[]);
        assert_eq!(again, SplitResult::default());
        let declined = fs::read_to_string(world.folder().join(DECLINED_FILE)).expect("declined");
        let Ok(Some(PyValue::List(items))) = parse_value(&declined) else {
            panic!("a list")
        };
        assert_eq!(items.len(), 1);
        world.expected = "snapshot-2";
        world.preview = 0;
        assert!(world.run(&[Say::Editor, Say::Verdict("abstain")]).declined);
        assert_eq!(world.sessions.borrow().len(), 2);
    }
}

#[test]
fn a_candidate_that_cannot_be_picked_starts_no_session() {
    let mut two = World::new();
    two.listing = format!("{ONE}  s:parent#part other 5 notes\n");
    let mut none = World::new();
    none.listing = "nothing here\n".to_owned();
    let mut conflicting = World::new();
    conflicting.conflicts = "[\"x\"]";
    for world in [two, none, conflicting] {
        assert_eq!(world.run(&[]), SplitResult::default());
        assert!(world.sessions.borrow().is_empty() && world.called("--apply") == 0);
    }
}

#[test]
fn an_oversized_input_is_refused_before_a_session() {
    let mut world = World::new();
    world.original = "x".repeat(crate::driver::session::MAX_INPUT_BYTES);
    let result = world.run(&[]);
    assert!(failed(&result, "editor input refused"));
    assert!(world.sessions.borrow().is_empty());
}

#[test]
fn spend_that_is_unknown_or_above_what_was_left_stops_the_run() {
    static EDITOR: Say = Say::Editor;
    static APPROVE: Say = Say::Verdict("approve");
    let cases: [(&[Say], usize, &str, bool); 4] = [
        (&[Say::Spent(&EDITOR, None)], 1, "editor session", false),
        (&[Say::Spent(&EDITOR, Some(5.0))], 1, "budget spent", true),
        (
            &[Say::Editor, Say::Spent(&APPROVE, None)],
            2,
            "checker session",
            false,
        ),
        (
            &[Say::Editor, Say::Spent(&APPROVE, Some(5.0))],
            2,
            "budget spent",
            true,
        ),
    ];
    for (says, sessions, words, known) in cases {
        let world = World::new();
        let result = world.run(says);
        assert!(failed(&result, words), "{:?}", result.failures);
        assert_eq!(result.cost_known, known);
        assert_eq!(world.sessions.borrow().len(), sessions);
        assert!(result.group.is_none() && world.called("--apply") == 0);
        assert!(!world.intent().exists());
    }
}

#[test]
fn a_budget_used_up_by_the_editor_starts_no_checker() {
    static EDITOR: Say = Say::Editor;
    let world = World::new();
    let result = world.run(&[Say::Spent(&EDITOR, Some(1.0))]);
    assert_eq!(result.failures, ["budget spent"]);
    assert_eq!(world.sessions.borrow().len(), 1);
}

#[test]
fn an_intent_of_a_committed_group_is_reported_once_and_never_applied_again() {
    let world = World::new();
    world.leave_intent();
    world.receipt(GROUP, "applied");
    let result = world.run(&[]);
    assert_eq!(result.group.as_deref(), Some(GROUP));
    assert!(result.undo.expect("undo").ends_with(GROUP) && result.failures.is_empty());
    assert!(!world.intent().exists());
    assert!(world.sessions.borrow().is_empty() && world.called("--apply") == 0);
    assert_eq!(world.called("curate"), 0);
}

#[test]
fn an_intent_that_committed_nothing_is_dropped_before_a_new_split() {
    for (receipt, pending) in [(None, false), (Some("undone"), false), (None, true)] {
        let mut world = World::new();
        world.pending = pending;
        world.leave_intent();
        if let Some(state) = receipt {
            world.receipt(GROUP, state);
        }
        let result = world.run(&GOOD);
        assert_eq!(result.failures, Vec::<String>::new());
        assert!(result.group.is_some_and(|group| group != GROUP));
        assert_eq!(world.called("--recover"), usize::from(pending));
        assert_eq!(world.called("--apply"), 1);
        assert!(!world.intent().exists());
    }
}

#[test]
fn a_pending_journal_is_recovered_before_the_receipt_decides() {
    let mut world = World::new();
    world.pending = true;
    world.recover_commits = true;
    world.leave_intent();
    // no receipt until `--recover` writes it: a receipt read before would drop the intent and split again
    let result = world.run(&[]);
    assert_eq!(result.group.as_deref(), Some(GROUP));
    assert_eq!(result.failures, Vec::<String>::new());
    assert_eq!(world.called("--apply"), 0);
    assert!(world.sessions.borrow().is_empty() && !world.intent().exists());
}

#[test]
fn an_intent_that_cannot_be_settled_stays_and_nothing_runs() {
    let mut recover = World::new();
    recover.pending = true;
    recover.recover = 2;
    recover.leave_intent();
    let receipt = World::new();
    receipt.leave_intent();
    receipt.receipt(GROUP, "half");
    let malformed = World::new();
    fs::create_dir_all(malformed.folder()).expect("state");
    fs::write(malformed.intent(), "{not json").expect("a bad intent");
    // a directory in the intent's place is there and unreadable: it must not be taken for no intent
    let folder = World::new();
    fs::create_dir_all(folder.intent()).expect("a folder");
    let result = folder.run(&[]);
    assert!(failed(&result, "is malformed") && folder.intent().is_dir());
    assert!(folder.sessions.borrow().is_empty() && folder.called("curate") == 0);
    for (world, words) in [
        (recover, "--recover failed: boom"),
        (receipt, "is unreadable"),
        (malformed, "is malformed"),
    ] {
        let before = fs::read(world.intent()).expect("the intent");
        let result = world.run(&[]);
        assert!(failed(&result, words), "{:?}", result.failures);
        assert_eq!(fs::read(world.intent()).expect("kept"), before);
        assert!(world.sessions.borrow().is_empty() && world.called("curate") == 0);
    }
}

#[test]
fn a_failed_apply_is_settled_by_the_receipt() {
    let mut committed = World::new();
    committed.apply = Apply::CommitsAndFails;
    let result = committed.run(&GOOD);
    assert!(result.group.is_some() && result.failures.is_empty());
    assert!(!committed.intent().exists());

    let mut refused = World::new();
    refused.apply = Apply::Fails;
    let result = refused.run(&GOOD);
    assert!(result.group.is_none() && failed(&result, "--apply failed: boom"));
    assert!(!refused.intent().exists());
}

#[test]
fn an_intent_that_cannot_be_removed_keeps_the_committed_group() {
    let mut world = World::new();
    world.apply = Apply::CommitsAndBlocksIntent;
    let result = world.run(&GOOD);
    assert!(result.group.is_some() && failed(&result, "not removed"));
}

#[test]
fn the_checker_is_shown_the_digest_of_the_proposal_and_the_destination() {
    let world = World::new();
    let _ = world.run(&GOOD);
    let case = [
        ("part", "s:parent#part"),
        ("topic", "child"),
        ("parent_text", "Stays."),
        ("child_heading", "Details"),
        ("child_text", "Moves."),
        ("expected", "snapshot-1"),
        ("destination", "d"),
    ];
    let want = digest_of(&dict(
        case.iter()
            .map(|(k, v)| (*k, PyValue::Str((*v).to_owned())))
            .collect(),
    ));
    assert!(world.sessions.borrow()[1][2].contains(&want));
}
