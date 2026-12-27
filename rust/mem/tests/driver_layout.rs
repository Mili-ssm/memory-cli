//! Keeps the drivers apart and the shared kit the only place that starts things (design note 2026-12-18, § 2): a
//! module of one driver entry names no other entry's module, and run locks, model sessions and child processes
//! appear only in the shared driver modules.
//!
//! Reads `src/` as text, with `std` only. Every file or folder of `src/driver/` that is not a shared module is an
//! entry. Rules it cannot see: a path through an alias (`use crate::driver as d; d::settle`), a glob
//! (`driver::*`), a `super::super::super` path from a deeper folder, and a process started through a re-exported
//! name other than `Command`, an `include!` of a `.rs` file from outside `src/driver/`. `clap::Command` (full
//! path, or imported from clap in a file that does not import `std::process::Command` too) is not a process; an
//! `include!` of a file that is not `.rs` is a breach, because the code it holds is not read.

use std::fs;
use std::path::{Path, PathBuf};

/// The shared modules of `src/driver/`: the kit. Every other file or folder there is a driver entry.
const SHARED: &[&str] = &[
    "codex",
    "env",
    "jobs",
    "mem_child",
    "paths",
    "run",
    "self_check",
    "session",
    "start",
];

/// The entries an entry may use besides itself (`auto` runs synthesize, integrate and split in process).
const MAY_USE: &[(&str, &[&str])] = &[("auto", &["synthesize", "integrate", "split"])];

/// What may start work, and the one shared module that holds it. `Command as` catches a renamed import.
const ONLY_IN: &[(&str, &str)] = &[
    ("take_run_lock", "driver/jobs.rs"),
    // the settings of a session, the name of a run folder and the age of a killed run are decided once
    ("disableAllHooks", "driver/run.rs"),
    ("\"%Y%m%d-%H%M%S\"", "driver/run.rs"),
    ("STALE_RUNNING_SECONDS", "driver/run.rs"),
    ("run_raw", "driver/session.rs"),
    ("run_codex", "driver/codex.rs"),
    ("Command::new", "driver/mem_child.rs"),
    ("Command as", "driver/mem_child.rs"),
    // every `mem` child starts there, under its limits
    ("run_captured", "driver/mem_child.rs"),
    // one order of places for the `claude` binary
    ("\"CLAUDE_CODE_EXECPATH\"", "driver/start.rs"),
    // an interrupt is `Stop::Interrupted`; its Python name is for what is written out
    ("\"KeyboardInterrupt\"", "driver.rs"),
];

/// A use that is justified where it stands: (token, file, number of uses, why). One more use is a breach.
const EXCEPTIONS: &[(&str, &str, usize, &str)] = &[(
    "Command::new",
    "driver.rs",
    1,
    "the hand-over to the Python entry, before any driver runs",
)];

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

/// The entry a file belongs to: `driver/<entry>/...` or `driver/<entry>.rs`; none for the shared modules.
fn entry_of(path: &str) -> Option<&str> {
    let first = path.strip_prefix("driver/")?.split(['/', '.']).next()?;
    (!SHARED.contains(&first)).then_some(first)
}

/// The names that follow `prefix` in `text`: `prefix::a`, `prefix::{a, b::c}` and `prefix::{a::{b}, c}` give the
/// first name of each item.
fn names_after<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    let ident = |s: &'a str| -> &'a str {
        let end = s
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(s.len());
        &s[..end]
    };
    let mut names = Vec::new();
    for (at, _) in text.match_indices(prefix) {
        let rest = &text[at + prefix.len()..];
        let Some(group) = rest.strip_prefix('{') else {
            names.push(ident(rest));
            continue;
        };
        let (mut depth, mut item_start) = (0, true);
        for (i, c) in group.char_indices() {
            match c {
                '{' => depth += 1,
                '}' if depth == 0 => break,
                '}' => depth -= 1,
                ',' if depth == 0 => item_start = true,
                c if item_start && !c.is_whitespace() => {
                    names.push(ident(&group[i..]));
                    item_start = false;
                }
                _ => {}
            }
        }
    }
    names
}

/// Whether the file at `path` names the driver module `module`: through `driver::`, through `super::super::` from a
/// folder of an entry, or through `super::` from the file of an entry that sits in `driver/` itself.
fn names_module(path: &str, text: &str, module: &str) -> bool {
    let beside_entries = path.matches('/').count() == 1;
    let prefixes: &[&str] = if beside_entries {
        &["driver::", "super::super::", "super::"]
    } else {
        &["driver::", "super::super::"]
    };
    prefixes
        .iter()
        .any(|prefix| names_after(text, prefix).contains(&module))
}

/// Whether `text` imports clap's `Command`: `use clap::Command`, or `Command` in a `use clap::{...}` list.
fn imports_clap_command(text: &str) -> bool {
    names_after(text, "use clap::").contains(&"Command")
}

/// Whether `text` also imports `std::process::Command`, in any scope: a bare `Command` may then be the process.
fn imports_process_command(text: &str) -> bool {
    names_after(text, "use std::process::").contains(&"Command")
}

/// The uses of `token` in `text` that can start a process: a `Command` path through clap, or a bare `Command` in a
/// file that imports clap's, is the argument parser.
fn uses_of(text: &str, token: &str) -> usize {
    let bare_is_clap = token.starts_with("Command")
        && imports_clap_command(text)
        && !imports_process_command(text);
    text.match_indices(token)
        .filter(|(at, _)| {
            let through_clap = text[..*at].ends_with("clap::");
            !(through_clap || bare_is_clap && !text[..*at].ends_with("::"))
        })
        .count()
}

/// Whether `text` has an `include!` of a file that is not `.rs`: the check reads only `.rs` files, so the code it
/// holds would escape both rules.
fn includes_unread_file(text: &str) -> bool {
    text.match_indices("include!(").any(|(at, _)| {
        let rest = &text[at + "include!(".len()..];
        !rest.trim_start().starts_with('"')
            || rest
                .split_once(')')
                .is_none_or(|(argument, _)| !argument.trim_end().ends_with(".rs\""))
    })
}

/// The breaches of both rules in `files`.
fn violations(files: &[(String, String)]) -> Vec<String> {
    let mut entries: Vec<&str> = files
        .iter()
        .filter_map(|(path, _)| entry_of(path))
        .collect();
    entries.sort_unstable();
    entries.dedup();
    let mut found = Vec::new();
    for (path, text) in files {
        if let Some(entry) = entry_of(path) {
            let allowed = MAY_USE
                .iter()
                .find(|e| e.0 == entry)
                .map_or(&[][..], |e| e.1);
            for other in &entries {
                if *other != entry && !allowed.contains(other) && names_module(path, text, other) {
                    found.push(format!("{path}: driver {entry} uses driver {other}"));
                }
            }
        }
        for (token, home) in ONLY_IN {
            let uses = uses_of(text, token);
            let allowed = EXCEPTIONS
                .iter()
                .find(|e| e.0 == *token && e.1 == path)
                .map_or(0, |e| e.2);
            if path.ends_with(home) || uses <= allowed {
                continue;
            }
            found.push(if allowed == 0 {
                format!("{path}: `{token}` belongs in {home}")
            } else {
                format!("{path}: `{token}` used {uses} times, {allowed} allowed")
            });
        }
        if includes_unread_file(text) {
            found.push(format!(
                "{path}: `include!` of a file that is not .rs is not read"
            ));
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
        file("driver/synthesize.rs", ""),
        file(
            "driver/settle/run.rs",
            "use crate::driver::synthesize::topics;",
        ),
        file(
            "driver/auto/run.rs",
            "use crate::driver::synthesize::topics;",
        ),
        file(
            "driver/settle/grouped.rs",
            "use crate::driver::{jobs, synthesize};",
        ),
        file(
            "driver/settle/nested.rs",
            "use crate::driver::{jobs::{a, b}, auto::{c, d}};",
        ),
        file(
            "driver/settle/renamed.rs",
            "use crate::driver::synthesize as s;",
        ),
        file(
            "driver/settle/up.rs",
            "use super::super::synthesize::topics;",
        ),
        file(
            "driver/settle/reexport.rs",
            "pub use crate::driver::synthesize::topics;",
        ),
        file("driver/settle/run2.rs", "let lock = take_run_lock(dir);"),
        file("driver/research/run.rs", "Command::new(\"claude\")"),
        file(
            "driver/research/alias.rs",
            "use std::process::Command as Cmd;\nCmd::new(\"x\")",
        ),
        file("driver/new_entry/run.rs", "use crate::driver::settle::run;"),
        file(
            "driver/research/parser.rs",
            "use clap::Command;\nCommand::new(\"x\"); clap::Command::new(\"y\");",
        ),
        file(
            "driver/research/grouped.rs",
            "use clap::{Arg, Command};\nCommand::new(\"x\");",
        ),
        file("driver/research/full.rs", "clap::Command::new(\"y\")"),
        file(
            "driver/research/both.rs",
            "use clap::Command;\nCommand::new(\"p\"); std::process::Command::new(\"q\");",
        ),
        file(
            "driver/research/scoped.rs",
            "use clap::Command;\nfn run() { use std::process::Command; Command::new(\"x\"); }",
        ),
        file("driver/settle.rs", "use super::synthesize::topics;"),
        file("driver/settle/inc.rs", "include!(\"kit.inc\");"),
        file("driver/settle/part.rs", "include!(\"part.rs\");"),
        file("driver/mem_child.rs", "Command::new(exe)"),
        file("driver.rs", "Command::new(a); Command::new(b);"),
        file("driver/settle/named.rs", "e.name == \"KeyboardInterrupt\""),
    ]);
    assert_eq!(
        breaches,
        [
            "driver/settle/run.rs: driver settle uses driver synthesize",
            "driver/settle/grouped.rs: driver settle uses driver synthesize",
            "driver/settle/nested.rs: driver settle uses driver auto",
            "driver/settle/renamed.rs: driver settle uses driver synthesize",
            "driver/settle/up.rs: driver settle uses driver synthesize",
            "driver/settle/reexport.rs: driver settle uses driver synthesize",
            "driver/settle/run2.rs: `take_run_lock` belongs in driver/jobs.rs",
            "driver/research/run.rs: `Command::new` belongs in driver/mem_child.rs",
            "driver/research/alias.rs: `Command as` belongs in driver/mem_child.rs",
            "driver/new_entry/run.rs: driver new_entry uses driver settle",
            "driver/research/both.rs: `Command::new` belongs in driver/mem_child.rs",
            "driver/research/scoped.rs: `Command::new` belongs in driver/mem_child.rs",
            "driver/settle.rs: driver settle uses driver synthesize",
            "driver/settle/inc.rs: `include!` of a file that is not .rs is not read",
            "driver.rs: `Command::new` used 2 times, 1 allowed",
            "driver/settle/named.rs: `\"KeyboardInterrupt\"` belongs in driver.rs",
        ]
    );
}

#[test]
fn every_exception_still_matches_a_use() {
    let files = sources();
    for (token, path, uses, why) in EXCEPTIONS {
        let found = files
            .iter()
            .find(|(p, _)| p == path)
            .map_or(0, |(_, text)| uses_of(text, token));
        assert_eq!(
            found, *uses,
            "the exception for {token} in {path} ({why}) allows {uses} uses: update or remove it"
        );
    }
}
