//! Keeps the drivers apart and the shared kit the only place that starts things (design note 2026-12-18, § 2): a
//! module of one driver entry names no other entry's module, and run locks, model sessions and child processes
//! appear only in the shared driver modules.
//!
//! Reads `src/` as text, with `std` only.

use std::fs;
use std::path::{Path, PathBuf};

/// The driver entries, each a folder `src/driver/<entry>/`, with the entries it may use (`auto` runs synthesize,
/// integrate and split in process).
const ENTRIES: &[(&str, &[&str])] = &[
    ("settle", &[]),
    ("research", &[]),
    ("synthesize", &[]),
    ("integrate", &[]),
    ("split", &[]),
    ("auto", &["synthesize", "integrate", "split"]),
    ("capture", &[]),
    ("corroborate", &[]),
];

/// What may start work, and the one shared module that holds it.
const ONLY_IN: &[(&str, &str)] = &[
    ("take_run_lock", "driver/jobs.rs"),
    ("run_raw", "driver/session.rs"),
    ("run_codex", "driver/codex.rs"),
    ("Command::new", "driver/mem_child.rs"),
];

/// A use that is justified where it stands: (token, file, why).
const EXCEPTIONS: &[(&str, &str, &str)] = &[
    (
        "Command::new",
        "driver.rs",
        "the hand-over to the Python entry, before any driver runs",
    ),
    (
        "Command::new",
        "driver/settle/self_check.rs",
        "`--self-check` runs `mem init STORE` in a temporary folder with its own cleared environment",
    ),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a readable source folder") {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The driver files and the binaries, as (path under `src/`, text).
fn sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src.join("driver"), &mut files);
    rust_files(&src.join("bin"), &mut files);
    files.push(src.join("driver.rs"));
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let shown = path.strip_prefix(&src).expect("under src");
            let text = fs::read_to_string(&path).expect("a readable file");
            (shown.to_string_lossy().replace('\\', "/"), text)
        })
        .collect()
}

/// The entry a file belongs to: `driver/<entry>/...` or `driver/<entry>.rs`.
fn entry_of(path: &str) -> Option<&'static str> {
    let rest = path.strip_prefix("driver/")?;
    let first = rest.split(['/', '.']).next()?;
    ENTRIES
        .iter()
        .map(|(name, _)| *name)
        .find(|name| *name == first)
}

fn names_module(text: &str, module: &str) -> bool {
    ["driver::", "super::super::"]
        .iter()
        .any(|prefix| text.contains(&format!("{prefix}{module}")))
}

/// The breaches of both rules in `files`.
fn violations(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (path, text) in files {
        if let Some(entry) = entry_of(path) {
            let allowed = ENTRIES
                .iter()
                .find(|(name, _)| *name == entry)
                .map_or(&[][..], |e| e.1);
            for (other, _) in ENTRIES {
                if *other != entry && !allowed.contains(other) && names_module(text, other) {
                    found.push(format!("{path}: driver {entry} uses driver {other}"));
                }
            }
        }
        for (token, home) in ONLY_IN {
            let excepted = EXCEPTIONS.iter().any(|(t, p, _)| t == token && p == path);
            if text.contains(token) && !path.ends_with(home) && !excepted {
                found.push(format!("{path}: `{token}` belongs in {home}"));
            }
        }
    }
    found
}

#[test]
fn a_driver_uses_no_other_driver_and_only_the_kit_starts_things() {
    let found = violations(&sources());
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn the_check_names_a_breach_of_either_rule() {
    let file = |path: &str, text: &str| (path.to_owned(), text.to_owned());
    let breaches = violations(&[
        file(
            "driver/settle/run.rs",
            "use crate::driver::synthesize::topics;",
        ),
        file(
            "driver/auto/run.rs",
            "use crate::driver::synthesize::topics;",
        ),
        file("driver/settle/run.rs", "let lock = take_run_lock(dir);"),
        file("driver/research/run.rs", "Command::new(\"claude\")"),
        file("driver/mem_child.rs", "Command::new(exe)"),
        file("driver/settle/self_check.rs", "Command::new(&plan.mem)"),
    ]);
    assert_eq!(
        breaches,
        [
            "driver/settle/run.rs: driver settle uses driver synthesize",
            "driver/settle/run.rs: `take_run_lock` belongs in driver/jobs.rs",
            "driver/research/run.rs: `Command::new` belongs in driver/mem_child.rs",
        ]
    );
}

#[test]
fn every_exception_still_matches_a_use() {
    let files = sources();
    for (token, path, why) in EXCEPTIONS {
        assert!(
            files
                .iter()
                .any(|(p, text)| p == path && text.contains(token)),
            "the exception for {token} in {path} ({why}) no longer applies: remove it"
        );
    }
}
