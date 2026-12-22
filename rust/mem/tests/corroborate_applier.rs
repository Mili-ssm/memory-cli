//! The Applier of the corroboration pass against what Python's gave for the same files and groups
//! (`tests/parity/corroborate_applier.golden.json`, written and held by `test_corroborate_applier.py`), with the
//! real `mem` and, for the undo, the real `mem-corroborate`; then `corroborate_applier_failing.golden.json`, the same
//! with a `mem` that does its work and exits 1.

use mem::driver::corroborate::applier::{Applier, Setup};
use mem::driver::corroborate::journal::Journal;
use mem_core::corroborate::{Action, ActionKind, Group, Lesson, Project};
use mem_core::memories::{Scope, load_memories};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The same halves as the Python test's.
const SECRET: [&str; 2] = ["AKIA", "Q7ZKD2MLPWXR5TNB"];

fn golden(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/parity")
        .join(name);
    let text = fs::read_to_string(path).expect("the golden file");
    serde_json::from_str(&text.replace("<SECRET>", &SECRET.concat())).expect("JSON")
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|items| items.iter().filter_map(text).collect())
        .unwrap_or_default()
}

fn project(root: &Path, name: &str) -> Project {
    Project {
        path: root.join(name),
        key: "cccccccccccc".to_owned(),
    }
}

fn action(root: &Path, row: &Value) -> Action {
    let kind = [
        ActionKind::Merge,
        ActionKind::MergeGlobal,
        ActionKind::WriteGlobal,
        ActionKind::Sighting,
        ActionKind::Cases,
        ActionKind::Link,
    ]
    .into_iter()
    .find(|kind| row["kind"] == kind.name())
    .expect("a kind");
    Action {
        kind,
        keep: text(&row["keep"]),
        drop: text(&row["drop"]),
        project: row["project"].as_str().map(|name| project(root, name)),
        claim: text(&row["claim"]),
        context: text(&row["context"]),
        record_kind: row["record_kind"].as_str().map(|_| "lesson"),
        weight: row["weight"].as_str().map(|_| "medium"),
        entries: strings(&row["entries"]),
        members: Vec::new(),
        target: text(&row["target"]),
        entry: text(&row["entry"]),
        member: text(&row["member"]),
        cases: strings(&row["cases"]),
    }
}

fn lessons(root: &Path, golden: &Value) -> Vec<Lesson> {
    let rows = golden["lessons"].as_object().expect("lessons");
    rows.iter()
        .map(|(id, row)| {
            let (folder, handle) = (row[0].as_str().expect("a folder"), &row[1]);
            let (scope, owner) = match folder.split_once('/') {
                Some((name, _)) => (Scope::Project, Some(project(root, name))),
                None => (Scope::Global, None),
            };
            let memory = load_memories(&root.join(folder), scope)
                .into_iter()
                .find(|m| *handle == m.handle.as_str())
                .expect("the record");
            Lesson {
                id: id.clone(),
                scope,
                project: owner,
                memory,
            }
        })
        .collect()
}

fn environment(root: &Path) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(name, _)| !name.starts_with("MEM_") && !name.starts_with("CLAUDE"))
        .collect();
    for (name, folder) in [
        ("HOME", "home"),
        ("MEM_DATA", "data"),
        ("MEM_MEMORIES", "gmem"),
        ("XDG_CONFIG_HOME", "cfg"),
        ("XDG_DATA_HOME", "share"),
    ] {
        env.insert(
            name.to_owned(),
            root.join(folder).to_str().expect("UTF-8").to_owned(),
        );
    }
    env.insert("MEM_TODAY".to_owned(), "2026-12-18".to_owned());
    env.insert("MEM_TEST_CLOCK".to_owned(), "1".to_owned());
    env
}

fn walk(root: &Path, folder: &Path, out: &mut Map<String, Value>) {
    for entry in fs::read_dir(folder).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            walk(root, &path, out);
        } else if !path.to_string_lossy().ends_with(".lock") {
            let text = fs::read_to_string(&path).expect("text");
            let name = relative(root, &path);
            out.insert(name, masked(&text, root).into());
        }
    }
}

fn relative(root: &Path, path: &Path) -> String {
    let inside = path.strip_prefix(root).expect("under the root");
    inside.to_string_lossy().replace('\\', "/")
}

/// The root and the clock of the curation log masked.
fn masked(text: &str, root: &Path) -> String {
    let text = text.replace(root.to_str().expect("UTF-8"), "<R>");
    let mut parts = text.split("\"t\": \"");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.split_once('"').map_or("", |(_, rest)| rest);
        out.push_str("\"t\": \"<T>\"");
        out.push_str(rest);
    }
    out
}

fn files(root: &Path) -> Value {
    let mut out = Map::new();
    for top in ["gmem", "p1", "p2"] {
        walk(root, &root.join(top), &mut out);
    }
    out.into()
}

fn rows(root: &Path, journal: &Path) -> Value {
    let text = fs::read_to_string(journal).expect("the journal");
    text.lines()
        .map(|line| {
            let mut row: Value = serde_json::from_str(line).expect("a row");
            let file = relative(root, Path::new(row["file"].as_str().expect("a file")));
            if file.ends_with(".curation-log") && !row["hash"].is_null() {
                row["hash"] = "<H>".into();
            }
            row["file"] = file.into();
            row
        })
        .collect::<Vec<_>>()
        .into()
}

fn write_initial(root: &Path, golden: &Value) {
    for (name, text) in golden["initial"].as_object().expect("files") {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        fs::write(path, text.as_str().expect("text")).expect("write");
    }
}

/// The Applier over the golden `name` with the `mem` that `mem_in` names, then the undo of its run.
fn check(name: &str, mem_in: impl FnOnce(&Path) -> PathBuf) {
    let golden = golden(name);
    let dir = tempfile::tempdir().expect("a temp folder");
    // macOS names its temporary folder through a link; Windows would add a `\\?\` that no tool prints
    let root: PathBuf = if cfg!(windows) {
        dir.path().to_path_buf()
    } else {
        dir.path().canonicalize().expect("resolved")
    };
    write_initial(&root, &golden);
    let run = root.join("data/corroborate/runs/one");
    fs::create_dir_all(&run).expect("the run folder");
    let env = environment(&root);
    let lessons = lessons(&root, &golden);
    let global = root.join("gmem");
    let mem = mem_in(&root);
    let mut applier = Applier::new(Setup {
        journal: Journal::new(&run),
        lessons: &lessons,
        global: Some(&global),
        cwd: &root,
        mem: &mem,
        env: &env,
        log: &|_| {},
    });
    let went: Vec<bool> = golden["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .map(|row| {
            let group = Group {
                ids: strings(&row["ids"]),
                claim: String::new(),
                context: String::new(),
            };
            let actions: Vec<Action> = row["actions"]
                .as_array()
                .expect("actions")
                .iter()
                .map(|a| action(&root, a))
                .collect();
            applier.apply(&group, &actions).expect("applied")
        })
        .collect();
    assert_eq!(json!(went), golden["applied"]);
    let counts: Map<String, Value> = applier
        .counts
        .entries()
        .into_iter()
        .map(|(name, n)| (name.to_owned(), n.into()))
        .collect();
    assert_eq!(Value::from(counts), golden["counts"]);
    assert_eq!(json!(applier.refused_ids), golden["refused_ids"]);
    assert_eq!(files(&root), golden["files"]);
    assert_eq!(rows(&root, &run.join("journal.jsonl")), golden["journal"]);

    let undone = Command::new(env!("CARGO_BIN_EXE_mem-corroborate"))
        .args(["undo", "one"])
        .current_dir(&root)
        .env_clear()
        .envs(&env)
        .status()
        .expect("mem-corroborate");
    assert!(undone.success());
    assert_eq!(files(&root), golden["after_undo"]);
}

/// A `mem` that runs the real one and then exits 1.
#[cfg(unix)]
fn failing_mem(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = root.join("mem-fails");
    let script = format!(
        "#!/bin/sh\n'{}' \"$@\"\nexit 1\n",
        env!("CARGO_BIN_EXE_mem")
    );
    fs::write(&path, script).expect("the script");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("executable");
    path
}

/// One test, so that no other thread starts a process while the script is being written.
#[test]
fn the_applier_and_the_undo_of_its_run_give_what_python_gives() {
    check("corroborate_applier.golden.json", |_| {
        PathBuf::from(env!("CARGO_BIN_EXE_mem"))
    });
    #[cfg(unix)]
    check("corroborate_applier_failing.golden.json", failing_mem);
}
