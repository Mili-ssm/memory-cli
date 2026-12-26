//! Every `mem-*` command refuses a `--budget` that is no positive number: exit 2 naming the value, before any
//! session, lock or file.

use std::process::{Command, Stdio};

/// (binary, the words before `--budget`)
const CALLS: &[(&str, &[&str])] = &[
    (env!("CARGO_BIN_EXE_mem-auto"), &["run"]),
    (
        env!("CARGO_BIN_EXE_mem-capture"),
        &["run", "--transcript", "t", "--out", "o"],
    ),
    (env!("CARGO_BIN_EXE_mem-corroborate"), &["run"]),
    (
        env!("CARGO_BIN_EXE_mem-corroborate"),
        &["fill", "--dry-run", "--out", "o"],
    ),
    (env!("CARGO_BIN_EXE_mem-corroborate"), &["digest"]),
    (env!("CARGO_BIN_EXE_mem-corroborate"), &["reword"]),
    (env!("CARGO_BIN_EXE_mem-integrate"), &["run"]),
    (env!("CARGO_BIN_EXE_mem-research"), &["a question"]),
    (env!("CARGO_BIN_EXE_mem-settle"), &["run"]),
    (env!("CARGO_BIN_EXE_mem-synthesize"), &["--topic", "a"]),
];

#[test]
fn a_budget_that_is_no_positive_number_is_refused_before_anything_is_written() {
    let home = tempfile::tempdir().expect("a folder");
    for (binary, words) in CALLS {
        for value in ["0", "-1", "nan", "inf", "abc"] {
            let mut command = Command::new(binary);
            command
                .args(*words)
                .args(["--budget", value])
                .current_dir(home.path())
                .stdin(Stdio::null())
                .env_clear();
            for name in ["HOME", "USERPROFILE", "LOCALAPPDATA", "XDG_CONFIG_HOME"] {
                command.env(name, home.path());
            }
            if let Some(system) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", system);
            }
            let done = command.output().expect("the binary runs");
            let said = String::from_utf8_lossy(&done.stderr);
            let call = format!("{binary} {words:?} --budget {value}: {said}");
            assert_eq!(done.status.code(), Some(2), "{call}");
            assert!(said.contains(&format!("{value:?}")), "{call}");
            let written = std::fs::read_dir(home.path()).expect("listed").count();
            assert_eq!(written, 0, "{call}");
        }
    }
}
