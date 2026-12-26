//! `reword_auto` through fake sessions, with the real `mem`: what `auto` will call.

#![cfg(unix)]

use mem::driver::corroborate::ask_file::Asked;
use mem::driver::corroborate::fill::auto::Call;
use mem::driver::corroborate::fill::{Host, Tool};
use mem::driver::corroborate::reword::auto::{Options, Report, reword_with};
use mem_core::config::Env;
use mem_core::corroborate::Spend;
use mem_core::py::json::value::parse_value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const OLD: &str = "A flaky test may hide a real race.";
const NEW: &str = "Where a test is flaky, a race may hide behind it.";

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    env: Env,
    process: HashMap<String, String>,
    cdir: PathBuf,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        let root = dir.path().canonicalize().expect("resolved");
        for folder in ["data", "gmem", "home"] {
            fs::create_dir_all(root.join(folder)).expect("folder");
        }
        fs::write(root.join("data/projects.json"), "{}").expect("registry");
        let record = format!(
            "---\nkind: lesson\nclaim: A flaky test may hide a real race.\ncreated: '2026-11-01'\n\
             observed: 2\nstatus: active\nsources:\n- session s1 project aaaaaaaaaaaa\n\
             - session s2 project bbbbbbbbbbbb\norigin: transcript\nreach: general\nweight: light\n\
             short: {OLD}\nshort_by: model\nversions:\n- 2026-11-10 {OLD}\nlog:\n\
             - 2026-11-21 session z1 failed\n- 2026-11-22 session z2 failed\n---\nbody\n"
        );
        fs::write(root.join("gmem/flaky.md"), record).expect("record");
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
        }
    }

    /// One run whose sessions answer a good rewording; `during` runs while the checker does.
    fn run(&self, during: impl Fn()) -> (Report, Vec<String>) {
        let host = Host {
            env: &self.env,
            process: &self.process,
            cdir: &self.cdir,
        };
        let tool = Tool {
            mem: PathBuf::from(env!("CARGO_BIN_EXE_mem")),
            env: self.process.clone(),
        };
        let mut asked = Vec::new();
        let mut sessions = |call: Call<'_>, _: &mut Spend| {
            asked.push(call.name.to_owned());
            let text = if call.name == "write" {
                format!(r#"{{"items": [{{"id": "g:flaky", "short": "{NEW}"}}]}}"#)
            } else {
                during();
                r#"{"verdicts": [{"id": "g:flaky", "faithful": true}]}"#.to_owned()
            };
            Ok(Asked {
                payload: parse_value(&text).ok().flatten(),
                cost: 0.1,
                ok: true,
                why: String::new(),
            })
        };
        let options = Options::default();
        let report = reword_with(&host, &tool, true, 0.25, &options, &mut sessions).expect("a run");
        (report, asked)
    }

    fn record_text(&self) -> String {
        fs::read_to_string(self.root.join("gmem/flaky.md")).expect("record")
    }
}

#[test]
fn a_checked_wording_is_written_once_and_the_version_is_spent() {
    let w = World::new();
    let (report, asked) = w.run(|| {});
    assert_eq!(asked, ["write", "check"]);
    assert_eq!(
        (report.asked, report.written, report.stopped.as_deref()),
        (1, 1, None)
    );
    assert!((report.cost - 0.2).abs() < 1e-9);
    let text = w.record_text();
    assert!(text.contains(NEW) && text.contains("reworded:"), "{text}");
    let state = fs::read_to_string(w.cdir.join("reword-attempts.json")).expect("state");
    assert!(state.contains(r#""spent": true"#), "{state}");
    assert_eq!(w.run(|| {}).1, Vec::<String>::new(), "nothing left");
}

#[test]
fn a_short_form_the_owner_wrote_during_the_run_stays() {
    let w = World::new();
    let path = w.root.join("gmem/flaky.md");
    let own = w
        .record_text()
        .replace(&format!("short: {OLD}"), "short: Mine.");
    let (report, _) = w.run(|| fs::write(&path, &own).expect("the owner's edit"));
    assert_eq!((report.written, report.changed), (0, 1));
    assert_eq!(w.record_text(), own);
}

#[test]
fn a_held_lock_or_a_state_that_cannot_be_read_stops_the_run_before_any_session() {
    let w = World::new();
    let lock = mem_core::platform::file_journal::take_run_lock(&w.cdir).expect("lock");
    let (report, asked) = w.run(|| {});
    assert_eq!(report.stopped.as_deref(), Some("a run is going"));
    assert_eq!(asked, Vec::<String>::new());
    drop(lock);
    let held = r#"{"lessons": {"g:flaky": {"count": 100000000000000000000000000000000000000000}}}"#;
    fs::write(w.cdir.join("reword-attempts.json"), held).expect("state");
    let before = w.record_text();
    let (report, asked) = w.run(|| {});
    assert!(
        report
            .stopped
            .expect("why")
            .contains("reword-attempts.json cannot be read")
    );
    assert_eq!((asked.len(), w.record_text()), (0, before));
    assert_eq!(
        fs::read_to_string(w.cdir.join("reword-attempts.json")).expect("state"),
        held
    );
    assert!(!w.cdir.join("runs").exists());
}

#[test]
fn a_file_that_cannot_be_read_fails_its_edit_and_the_paid_pass_is_kept() {
    let w = World::new();
    let before = w.record_text();
    // a folder in its place: it is there and cannot be read
    let settle = w.root.join("gmem/.settle-state.json");
    let (report, asked) = w.run(|| fs::create_dir(&settle).expect("folder"));
    assert_eq!(asked, ["write", "check"]);
    assert_eq!((report.written, report.failed_edits), (0, 1));
    assert_eq!((report.stopped, w.record_text()), (None, before));
    assert!(w.cdir.join("reword-attempts.json").is_file());
}
