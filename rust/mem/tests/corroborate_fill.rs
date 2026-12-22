//! `fill_auto` through fake sessions, with the real `mem`: what `auto` will call.

#![cfg(unix)]

use mem::driver::corroborate::ask_file::Asked;
use mem::driver::corroborate::fill::auto::{Call, Report, fill_with};
use mem::driver::corroborate::fill::{Host, Tool};
use mem_core::config::Env;
use mem_core::corroborate::Spend;
use mem_core::py::json::value::{PyValue, parse_value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const CLAIM: &str = "A flaky test may hide a real race.";
const GOOD: &str = "A flaky test may hide a race.";

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    env: Env,
    process: HashMap<String, String>,
    cdir: PathBuf,
    /// The `mem` the run calls.
    mem: PathBuf,
}

fn record(claim: &str) -> String {
    format!(
        "---\nkind: lesson\nclaim: {claim}\ncreated: '2026-11-01'\nobserved: 2\nstatus: active\nsources:\n\
         - session s1 project aaaaaaaaaaaa\n- session s2 project bbbbbbbbbbbb\norigin: transcript\n\
         reach: general\nweight: light\n---\nbody\n"
    )
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        let root = dir.path().canonicalize().expect("resolved");
        for folder in ["data", "gmem", "home"] {
            fs::create_dir_all(root.join(folder)).expect("folder");
        }
        fs::write(root.join("data/projects.json"), "{}").expect("registry");
        fs::write(root.join("gmem/flaky.md"), record(CLAIM)).expect("record");
        let path = |name: &str| root.join(name).to_string_lossy().into_owned();
        let pairs = [
            ("MEM_DATA", path("data")),
            ("MEM_MEMORIES", path("gmem")),
            ("HOME", path("home")),
            ("XDG_CONFIG_HOME", path("cfg")),
            ("PATH", std::env::var("PATH").unwrap_or_default()),
        ];
        let env = Env::from_pairs(pairs.iter().map(|(k, v)| (*k, v.as_str())));
        let process = pairs.map(|(k, v)| (k.to_owned(), v)).into();
        let cdir = root.join("data/corroborate");
        Self {
            _dir: dir,
            root,
            env,
            process,
            cdir,
            mem: PathBuf::from(env!("CARGO_BIN_EXE_mem")),
        }
    }

    /// Calls `mem` through a shell script that runs `body`, `$mem` the real one; its folder is the run's.
    fn wrap_mem(&mut self, body: &str) {
        let path = self.root.join("mem-wrapper");
        let text = format!("#!/bin/sh\nmem='{}'\n{body}\n", env!("CARGO_BIN_EXE_mem"));
        // written by a child: a test thread that spawns meanwhile must not hold it open for writing
        let made = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "printf %s \"$1\" > \"$2\" && chmod 700 \"$2\"",
                "sh",
                &text,
            ])
            .arg(&path)
            .status()
            .expect("sh");
        assert!(made.success());
        self.mem = path;
    }

    /// The text of `name` in the only run folder.
    fn run_file(&self, name: &str) -> String {
        let run = fs::read_dir(self.cdir.join("runs"))
            .expect("runs")
            .next()
            .expect("a run")
            .expect("entry");
        fs::read_to_string(run.path().join(name)).expect("run file")
    }

    /// One run whose sessions answer `answers` by name (`write`, `check`); the names asked.
    fn run(&self, answers: impl Fn(&str) -> Option<String>) -> (Report, Vec<String>) {
        let host = Host {
            env: &self.env,
            process: &self.process,
            cdir: &self.cdir,
        };
        let tool = Tool {
            mem: self.mem.clone(),
            env: self.process.clone(),
        };
        let mut asked = Vec::new();
        let mut sessions = |call: Call<'_>, _: &mut Spend| {
            asked.push(call.name.to_owned());
            let payload = answers(call.name).and_then(|text| parse_value(&text).ok().flatten());
            Ok(Asked {
                ok: payload.is_some(),
                payload,
                cost: 0.1,
                why: String::new(),
            })
        };
        let report = fill_with(&host, &tool, true, 0.25, &mut sessions).expect("a run");
        (report, asked)
    }

    fn record_text(&self) -> String {
        fs::read_to_string(self.root.join("gmem/flaky.md")).expect("record")
    }

    fn attempts(&self) -> PyValue {
        let text = fs::read_to_string(self.cdir.join("fill-attempts.json")).expect("state");
        parse_value(&text).expect("held").expect("JSON")
    }
}

fn writer(short: &str) -> String {
    format!(r#"{{"items": [{{"id": "g:flaky", "short": "{short}", "topic": "testing"}}]}}"#)
}

fn verdict(faithful: bool) -> String {
    format!(r#"{{"verdicts": [{{"id": "g:flaky", "faithful": {faithful}}}]}}"#)
}

fn answers(short: &'static str, faithful: bool) -> impl Fn(&str) -> Option<String> {
    move |name| {
        Some(if name == "write" {
            writer(short)
        } else {
            verdict(faithful)
        })
    }
}

#[test]
fn a_checked_short_form_is_written_as_the_models_and_saved_in_the_status() {
    let w = World::new();
    let (report, asked) = w.run(answers(GOOD, true));
    assert_eq!(asked, ["write", "check"]);
    assert_eq!(
        (report.asked, report.written, report.stopped.as_deref()),
        (1, 1, None)
    );
    assert!((report.cost - 0.2).abs() < 1e-9);
    let text = w.record_text();
    assert!(
        text.contains(GOOD) && text.contains("short_by: model"),
        "{text}"
    );
    let status = fs::read_to_string(w.cdir.join("status.json")).expect("status");
    assert!(status.contains(r#""written": 1"#), "{status}");
    assert_eq!(
        w.run(answers(GOOD, true)).1,
        Vec::<String>::new(),
        "nothing left"
    );
}

#[test]
fn a_general_lesson_refused_twice_goes_to_triage_and_is_not_asked_again() {
    let w = World::new();
    let (by_code, asked) = w.run(answers("A flaky test always hides a race.", true));
    assert_eq!(asked, ["write"], "the checker is not paid");
    assert_eq!((by_code.refused_code, by_code.to_triage), (1, 0));
    let (by_check, _) = w.run(answers(GOOD, false));
    assert_eq!(
        (by_check.refused_check, by_check.to_triage, by_check.left),
        (1, 1, 0)
    );
    assert!(
        w.record_text().contains("triage: pending"),
        "{}",
        w.record_text()
    );
    let (third, asked) = w.run(answers(GOOD, true));
    assert_eq!((third.asked, asked.len()), (0, 0));
}

#[test]
fn a_failed_session_charges_no_lesson_and_three_of_them_make_the_fill_wait() {
    let w = World::new();
    for _ in 0..2 {
        let (report, _) = w.run(|_| None);
        assert!(
            report
                .stopped
                .expect("why")
                .starts_with("the writer session")
        );
    }
    let (report, asked) = w.run(|name| (name == "write").then(|| writer(GOOD)));
    assert_eq!(asked, ["write", "check"]);
    assert!(
        report
            .stopped
            .expect("why")
            .starts_with("the checker session")
    );
    assert_eq!(
        w.attempts().get("lessons"),
        Some(&PyValue::Dict(Vec::new()))
    );
    let (waiting, asked) = w.run(answers(GOOD, true));
    assert_eq!((waiting.asked, asked.len()), (0, 0));
    assert_eq!(
        waiting.stopped.as_deref(),
        Some("waiting for the lessons to change")
    );
    assert!(!w.record_text().contains("short:"));
}

#[test]
fn a_short_form_the_owner_wrote_during_the_run_stays() {
    let w = World::new();
    let path = w.root.join("gmem/flaky.md");
    let (report, _) = w.run(|name| {
        if name == "check" {
            let own = record(CLAIM).replace("weight: light\n", "weight: light\nshort: Mine.\n");
            fs::write(&path, own).expect("the owner's edit");
            return Some(verdict(true));
        }
        Some(writer(GOOD))
    });
    assert_eq!((report.written, report.dropped), (0, 1));
    assert!(w.record_text().contains("short: Mine."));
}

#[test]
fn an_attempt_count_past_64_bits_ends_the_run_and_writes_no_record() {
    let w = World::new();
    fs::create_dir_all(&w.cdir).expect("folder");
    let digest = mem_core::memories::claim_digest(CLAIM);
    let held = format!(
        r#"{{"lessons": {{"g:flaky": {{"digest": "{digest}", "count": 100000000000000000000000000000000}}}}}}"#
    );
    fs::write(w.cdir.join("fill-attempts.json"), &held).expect("state");
    let (report, asked) = w.run(answers(GOOD, true));
    assert_eq!(asked, Vec::<String>::new());
    assert!(
        report
            .stopped
            .expect("why")
            .starts_with("the attempts cannot be read")
    );
    assert_eq!(
        fs::read_to_string(w.cdir.join("fill-attempts.json")).expect("state"),
        held
    );
}

#[test]
fn a_held_lock_stops_the_run_before_anything() {
    let w = World::new();
    let lock = mem_core::platform::file_journal::take_run_lock(&w.cdir).expect("lock");
    let (report, asked) = w.run(answers(GOOD, true));
    assert_eq!(asked, Vec::<String>::new());
    assert_eq!(report.stopped.as_deref(), Some("a run is going"));
    assert!(!w.cdir.join("status.json").exists());
    drop(lock);
}

#[test]
fn a_claim_changed_after_the_plan_is_not_written() {
    let w = World::new();
    let path = w.root.join("gmem/flaky.md");
    let (report, _) = w.run(|name| {
        if name == "check" {
            fs::write(&path, record("A slow test may hide a real race.")).expect("the edit");
            return Some(verdict(true));
        }
        Some(writer(GOOD))
    });
    assert_eq!((report.written, report.left), (0, 1));
    assert!(!w.record_text().contains("short:"), "{}", w.record_text());
}

/// Runs over two lessons that both pass the checks.
fn run_two(w: &World) -> Report {
    fs::write(w.root.join("gmem/other.md"), record(CLAIM)).expect("record");
    let items = ["flaky", "other"]
        .map(|handle| format!(r#"{{"id": "g:{handle}", "short": "{GOOD}", "topic": "testing"}}"#));
    let verdicts =
        ["flaky", "other"].map(|handle| format!(r#"{{"id": "g:{handle}", "faithful": true}}"#));
    w.run(|name| {
        Some(if name == "write" {
            format!(r#"{{"items": [{}]}}"#, items.join(","))
        } else {
            format!(r#"{{"verdicts": [{}]}}"#, verdicts.join(","))
        })
    })
    .0
}

#[test]
fn an_apply_that_fails_after_one_write_reads_it_back_and_charges_both() {
    let mut w = World::new();
    // the journal of the first edit cannot be written
    w.wrap_mem("\"$mem\" \"$@\"\ncode=$?\nmkdir journal.jsonl\nexit $code");
    let report = run_two(&w);
    assert_eq!(report.stopped.as_deref(), Some("the apply failed"));
    let other = fs::read_to_string(w.root.join("gmem/other.md")).expect("record");
    let written = [w.record_text(), other]
        .iter()
        .filter(|text| text.contains(GOOD))
        .count();
    assert_eq!(written, 1);
    let attempts = w.attempts();
    let Some(PyValue::Dict(lessons)) = attempts.get("lessons") else {
        panic!("{attempts:?}");
    };
    let mut counts: Vec<_> = lessons
        .iter()
        .map(|(_, held)| held.get("count").cloned())
        .collect();
    counts.sort_by_key(|count| format!("{count:?}"));
    assert_eq!(counts, [Some(PyValue::Int(1)), Some(PyValue::Int(2))]);
    let failures = attempts.get("failures").and_then(|f| f.get("count"));
    assert_eq!(failures, Some(&PyValue::Int(1)));
    let log = w.run_file("log.txt");
    assert!(log.contains("the apply failed: "), "{log}");
}

#[test]
fn an_applied_json_that_cannot_be_written_keeps_the_writes_and_counts_no_failure() {
    let mut w = World::new();
    w.wrap_mem("mkdir -p applied.json\nexec \"$mem\" \"$@\"");
    let (report, _) = w.run(answers(GOOD, true));
    assert_eq!((report.written, report.dropped, report.left), (1, 0, 0));
    let why = report.stopped.expect("why");
    assert!(
        why.starts_with("applied.json could not be written"),
        "{why}"
    );
    assert!(w.record_text().contains(GOOD));
    let failures = w
        .attempts()
        .get("failures")
        .and_then(|f| f.get("count"))
        .cloned();
    assert_eq!(failures, Some(PyValue::Int(0)));
    let log = w.run_file("log.txt");
    assert!(log.contains("applied.json could not be written"), "{log}");
}
