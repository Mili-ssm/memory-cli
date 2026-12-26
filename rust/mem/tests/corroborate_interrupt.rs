//! An interrupt that arrives while the Applier runs `mem`: what the finished command changed is journalled and no
//! further `mem` call starts. A binary of its own, because the interrupt flag belongs to the process.
#![cfg(unix)]

use mem::driver::corroborate::applier::{Applier, Setup};
use mem::driver::corroborate::journal::Journal;
use mem_core::corroborate::{Action, ActionKind, Group, Lesson};
use mem_core::memories::{Scope, load_memories};
use mem_core::platform::interrupt;
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn a_command_that_finished_is_journalled_and_nothing_starts_after_an_interrupt() {
    let dir = tempfile::tempdir().expect("a temp folder");
    let root = dir.path().canonicalize().expect("resolved");
    let (global, run) = (root.join("gmem"), root.join("run"));
    for folder in [&global, &run] {
        fs::create_dir(folder).expect("folder");
    }
    for (name, claim) in [("a", "Pin the toolchain."), ("b", "Pin the tool chain.")] {
        let text = format!(
            "---\nkind: lesson\nclaim: {claim}\ncreated: '2026-11-01'\nobserved: 1\nstatus: active\n---\n"
        );
        fs::write(global.join(format!("{name}.md")), text).expect("record");
    }
    let lessons: Vec<Lesson> = load_memories(&global, Scope::Global)
        .into_iter()
        .map(|memory| Lesson {
            id: format!("g:{}", memory.handle),
            scope: Scope::Global,
            project: None,
            memory,
        })
        .collect();
    let env = [
        ("HOME", "home"),
        ("MEM_DATA", "data"),
        ("MEM_MEMORIES", "gmem"),
        ("XDG_CONFIG_HOME", "cfg"),
    ]
    .map(|(name, folder)| {
        (
            name.to_owned(),
            root.join(folder).to_string_lossy().into_owned(),
        )
    })
    .into();
    interrupt::install();
    let calls = Cell::new(0);
    // the line of a finished call: the interrupt arrives between the command and its journal row
    let log = |_: &str| {
        calls.set(calls.get() + 1);
        let sent = Command::new("kill")
            .args(["-INT", &std::process::id().to_string()])
            .status();
        assert!(sent.expect("kill").success());
        while interrupt::requested().is_none() {
            std::thread::yield_now();
        }
    };
    let mut applier = Applier::new(Setup {
        journal: Journal::new(&run),
        lessons: &lessons,
        global: Some(&global),
        cwd: &root,
        mem: Path::new(env!("CARGO_BIN_EXE_mem")),
        env: &env,
        log: &log,
    });
    let merge = Action {
        kind: ActionKind::MergeGlobal,
        keep: Some("g:a".to_owned()),
        drop: Some("g:b".to_owned()),
        ..Action::default()
    };
    let group = Group {
        ids: vec!["g:a".to_owned(), "g:b".to_owned()],
        claim: String::new(),
        context: String::new(),
    };
    let ended = applier.apply(&group, &[merge.clone(), merge]);
    assert_eq!(
        ended.err().map(|stop| stop.error().name),
        Some("KeyboardInterrupt")
    );
    assert_eq!(calls.get(), 1);
    assert!(applier.refused_ids.is_empty());
    let journal = fs::read_to_string(run.join("journal.jsonl")).expect("the journal");
    assert!(journal.contains("b.md"), "{journal}");
}
