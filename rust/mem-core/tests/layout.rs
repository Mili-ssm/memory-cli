//! Keeps the crate's top-level modules a DAG and the OS bindings inside `platform`.
//!
//! Reads `src/` with `std` only. A module may use only modules of a lower rank, so a cycle cannot form.

use std::fs;
use std::path::{Path, PathBuf};

/// Lowest rank first; a module may name only modules of a lower rank (the same rank is no edge either).
const RANKS: &[&[&str]] = &[
    &["py"],
    &["yaml"],
    &["frontmatter"],
    &["files"],
    &["config"],
    &["platform", "usage"],
    &["memories"],
    &["notes"],
    &["session"],
];

/// Crates that bind to the operating system; only `platform` may name them.
const OS_CRATES: &[&str] = &["rustix", "windows_sys"];

fn rank(module: &str) -> Option<usize> {
    RANKS.iter().position(|group| group.contains(&module))
}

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

fn sources() -> Vec<(PathBuf, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("a UTF-8 source file");
            let rel = path.strip_prefix(&src).expect("under src").to_owned();
            (rel, text)
        })
        .collect()
}

/// The top-level module a source file belongs to: `memories/scan/x.rs` and `py.rs` give `memories` and `py`.
fn owner(rel: &Path) -> String {
    let first = rel.components().next().expect("a path");
    let name = first.as_os_str().to_string_lossy();
    name.strip_suffix(".rs").unwrap_or(&name).to_owned()
}

/// Lines of code, without whole-line comments.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
}

/// Top-level modules named after each `crate::` in `line`: `crate::a::b` gives `a`, `crate::{a, b::c}` gives `a`, `b`.
fn crate_edges(line: &str) -> Vec<String> {
    let ident = |text: &str| -> String {
        text.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    };
    let mut edges = Vec::new();
    for part in line.split("crate::").skip(1) {
        if let Some(group) = part.strip_prefix('{') {
            let mut depth = 0;
            let mut item = true;
            for (at, c) in group.char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' if depth == 0 => break,
                    '}' => depth -= 1,
                    ',' if depth == 0 => item = true,
                    c if item && depth == 0 && !c.is_whitespace() => {
                        edges.push(ident(&group[at..]));
                        item = false;
                    }
                    _ => {}
                }
            }
        } else {
            edges.push(ident(part));
        }
    }
    edges.retain(|name| !name.is_empty());
    edges
}

#[test]
fn top_level_modules_form_a_dag() {
    let mut broken = Vec::new();
    for (rel, text) in sources() {
        let from = owner(&rel);
        if from == "lib" {
            continue;
        }
        let Some(from_rank) = rank(&from) else {
            broken.push(format!(
                "{}: module `{from}` has no rank in RANKS (tests/layout.rs)",
                rel.display()
            ));
            continue;
        };
        for line in code_lines(&text) {
            for to in crate_edges(line) {
                if to == from {
                    continue;
                }
                match rank(&to) {
                    Some(to_rank) if to_rank < from_rank => {}
                    Some(_) => broken.push(format!(
                        "{}: `{from}` uses `{to}`, which is not below it ({line})",
                        rel.display()
                    )),
                    None => broken.push(format!(
                        "{}: `{from}` uses `crate::{to}`, which has no rank in RANKS (tests/layout.rs)",
                        rel.display()
                    )),
                }
            }
        }
    }
    assert!(
        broken.is_empty(),
        "module edges against the order {RANKS:?}:\n{}",
        broken.join("\n")
    );
}

#[test]
fn every_top_level_module_has_a_rank() {
    let declared = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs"))
        .expect("lib.rs");
    for line in declared.lines() {
        let Some(name) = line
            .strip_prefix("pub mod ")
            .or_else(|| line.strip_prefix("mod "))
            .and_then(|rest| rest.strip_suffix(';'))
        else {
            continue;
        };
        assert!(
            rank(name).is_some(),
            "src/lib.rs declares module `{name}`, which has no rank in RANKS (tests/layout.rs)"
        );
    }
}

#[test]
fn os_bindings_stay_in_platform() {
    let mut found = Vec::new();
    for (rel, text) in sources() {
        if owner(&rel) == "platform" {
            continue;
        }
        for line in code_lines(&text) {
            for krate in OS_CRATES {
                if line.contains(krate) {
                    found.push(format!(
                        "{}: names `{krate}` outside src/platform/ ({})",
                        rel.display(),
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "OS bindings outside platform:\n{}",
        found.join("\n")
    );
}
