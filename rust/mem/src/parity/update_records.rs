//! `mem __update [--scope project|global] FILE < steps.json`: a hidden, test-only entry for the differential test
//! of the write core (`tests/parity/test_update_records.py`; `__state-dir` and `__hold-write-lock` serve `test_write_lock_cross.py`). It applies the steps one by one under the write
//! lock, as a command does (`confirm` writes up to three times): each step may log the file first
//! (`memories::log_before`, the `.curation-log` beside it) and then `memories::update` it. The stamp of the log
//! line is `usage::utc_stamp` (`MEM_TEST_CLOCK=1` with `MEM_TEST_NOW`). Prints the canonical JSON of the memory
//! read back after the last step; exit 1 when Python refuses the update too, 3 when only Python can write it. Not in `--help`, not a supported command.
//!
//! `mem __state-dir` prints the folder the write lock lives in (nothing, exit 1, when there is none) and
//! `mem __hold-write-lock` takes the lock, prints `held` and releases it when a line arrives on standard input:
//! the cross-implementation lock tests (`tests/parity/test_write_lock_cross.py`) start from them.
//!
//! Standard input is `[{"today": "YYYY-MM-DD", "log": "<action>" | null, "changes": [[key, value], ...]}, ...]`:
//! a value is JSON `null` to remove the key, else the canonical node of `mem __yaml-dump`
//! A step may carry `"bump": "observed"`: the integer field is raised by one from the memory as the lock holds it
//! (the read-modify-write of `observe`), so the tests can show that no update is lost between processes.
//! (`["str", "x"]`, `["date", "2026-12-06"]`, `["int", "3"]`, `["list", [...]]`, `["null"]` for a YAML null).

use super::yaml_dump::decode;
use mem_core::config::Env;
use mem_core::memories::{self, Scope, UpdateError};
use mem_core::platform::write_lock::{self, BUSY_EXIT, LockError, NO_STATE_FOLDER};
use mem_core::usage;
use mem_core::yaml::Value;
use serde_json::Value as Json;
use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;

/// The command word that selects this entry.
pub(super) const COMMAND: &str = "__update";
/// The exit of a write Python makes and this port does not (the real command would hand the call over).
const ONLY_PYTHON: i32 = 3;

struct Step {
    today: String,
    log: Option<String>,
    bump: bool,
    changes: Vec<(String, Option<Value>)>,
}

fn step(node: &Json) -> Result<Step, String> {
    let text = |key: &str| node.get(key).and_then(Json::as_str).map(str::to_owned);
    let changes = node
        .get("changes")
        .and_then(Json::as_array)
        .ok_or("a step needs its changes")?
        .iter()
        .map(|pair| match pair.as_array().map(Vec::as_slice) {
            Some([Json::String(key), Json::Null]) => Ok((key.clone(), None)),
            Some([Json::String(key), value]) => Ok((key.clone(), Some(decode(value)?))),
            _ => Err(format!("{pair}: a change is [key, value]")),
        })
        .collect::<Result<_, String>>()?;
    Ok(Step {
        today: text("today").ok_or("a step needs its today")?,
        log: text("log"),
        bump: text("bump").as_deref() == Some("observed"),
        changes,
    })
}

fn arguments(args: &[OsString]) -> Option<(Scope, PathBuf)> {
    match args {
        [file] => Some((Scope::Global, PathBuf::from(file))),
        [flag, name, file] if flag == "--scope" => {
            let scope = match name.to_str()? {
                "project" => Scope::Project,
                "global" => Scope::Global,
                _ => return None,
            };
            Some((scope, PathBuf::from(file)))
        }
        _ => None,
    }
}

/// The exit code for a failure and its message: 1 for what Python refuses too, 3 for what only Python writes.
type Failure = (i32, String);

fn apply(scope: Scope, file: &PathBuf, steps: &[Step], env: &Env) -> Result<String, Failure> {
    let folder = file
        .parent()
        .ok_or((1, "the file has no folder".to_owned()))?;
    let mut memory = memories::load_memories(folder, scope)
        .into_iter()
        .find(|m| m.path.as_ref() == Some(file))
        .ok_or((1, "the file is not a memory of its folder".to_owned()))?;
    memories::writable(&memory).map_err(|e| (ONLY_PYTHON, e.to_string()))?; // before the first side effect
    for step in steps {
        if let Some(action) = &step.log {
            memories::log_before(&memory, action, &usage::utc_stamp(env))
                .map_err(|e| (1, e.text()))?;
        }
        let mut changes = step.changes.clone();
        if step.bump {
            let next = memory.observed.parse::<u64>().map_or(1, |n| n + 1);
            changes.push(("observed".to_owned(), Some(Value::Int(next.to_string()))));
        }
        memory = memories::update(&memory, &step.today, &changes).map_err(|e| match e {
            UpdateError::OnlyPython(why) => (ONLY_PYTHON, why),
            other => (1, other.to_string()),
        })?;
    }
    Ok(memories::to_json(&[memory]))
}

/// Runs `__update` with the arguments after the command word and returns the exit code.
pub(super) fn run(args: &[OsString]) -> i32 {
    let Some((scope, file)) = arguments(args) else {
        eprintln!("usage: mem __update [--scope project|global] FILE < steps.json");
        return 2;
    };
    let mut input = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut input) {
        eprintln!("cannot read standard input: {error}");
        return 2;
    }
    let steps = match serde_json::from_str::<Vec<Json>>(&input)
        .map_err(|e| e.to_string())
        .and_then(|nodes| nodes.iter().map(step).collect::<Result<Vec<_>, _>>())
    {
        Ok(steps) => steps,
        Err(error) => {
            eprintln!("bad steps: {error}");
            return 2;
        }
    };
    let env = Env::from_process();
    match write_lock::held_in_state(&env, None, || apply(scope, &file, &steps, &env)) {
        Ok(Ok(json)) => {
            println!("{json}");
            0
        }
        Ok(Err((code, error))) => {
            eprintln!("mem: {error}");
            code
        }
        Err(LockError::Busy(busy)) => {
            eprintln!("mem: {busy}");
            BUSY_EXIT
        }
        Err(LockError::Io(error)) => {
            eprintln!("mem: {error}");
            1
        }
        Err(LockError::NoStateFolder) => {
            eprintln!("mem: {NO_STATE_FOLDER}");
            ONLY_PYTHON
        }
    }
}

/// The command word of the lock folder entry.
pub(super) const STATE_DIR: &str = "__state-dir";
/// The command word of the lock holder entry.
pub(super) const HOLD: &str = "__hold-write-lock";

/// Runs `__state-dir`: the lock folder on a line, or exit 1 without one.
pub(super) fn run_state_dir(_args: &[OsString]) -> i32 {
    match mem_core::config::state_dir(&Env::from_process()) {
        Some(folder) => {
            println!("{}", folder.display());
            0
        }
        None => 1,
    }
}

/// Runs `__hold-write-lock`: holds the lock until a line arrives on standard input.
pub(super) fn run_hold(_args: &[OsString]) -> i32 {
    let held = write_lock::held_in_state(&Env::from_process(), None, || {
        println!("held");
        let mut release = String::new();
        let _ = std::io::stdin().read_line(&mut release);
    });
    match held {
        Ok(()) => 0,
        Err(LockError::Busy(busy)) => {
            eprintln!("mem: {busy}");
            BUSY_EXIT
        }
        Err(LockError::Io(error)) => {
            eprintln!("mem: {error}");
            1
        }
        Err(LockError::NoStateFolder) => {
            eprintln!("mem: {NO_STATE_FOLDER}");
            ONLY_PYTHON
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{arguments, step};
    use mem_core::memories::Scope;
    use mem_core::yaml::Value;
    use std::ffi::OsString;

    #[test]
    fn a_step_reads_its_changes_with_null_meaning_remove() {
        let json = serde_json::json!({
            "today": "2026-12-06",
            "log": "confirm",
            "changes": [["a", null], ["b", ["date", "2026-12-06"]], ["c", ["null"]]]
        });
        let parsed = step(&json).expect("a step");
        assert_eq!(parsed.log.as_deref(), Some("confirm"));
        assert_eq!(parsed.changes[0], ("a".to_owned(), None));
        assert_eq!(
            parsed.changes[1].1,
            Some(Value::Date("2026-12-06".to_owned()))
        );
        assert_eq!(parsed.changes[2].1, Some(Value::Null));
        assert!(step(&serde_json::json!({"changes": []})).is_err());
    }

    #[test]
    fn the_scope_defaults_to_global() {
        let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            arguments(&args(&["f.md"])).map(|a| a.0),
            Some(Scope::Global)
        );
        assert_eq!(
            arguments(&args(&["--scope", "project", "f.md"])).map(|a| a.0),
            Some(Scope::Project)
        );
        assert!(arguments(&args(&["--scope", "x", "f.md"])).is_none());
    }
}
