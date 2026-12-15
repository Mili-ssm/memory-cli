//! A hand-over after the first write rolls the store back first, so Python can import from scratch.
//! Unix only: the forced failure is a store path with two leading slashes, which Windows reads otherwise.
#![cfg(unix)]

use super::{Outcome, Request, import_notes};
use crate::config::Env;
use std::fs;
use std::path::{Path, PathBuf};

const NOTE: &str = include_str!(
    "../../../../../tests/fixtures/valid/knowledge/computing/attention-replaces-recurrence.md"
);
const TOPICS: &str = include_str!("../../../../../tests/fixtures/valid/topics.yaml");

/// Every file under `root` with its bytes, folders included (as `None`).
fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.push((path.clone(), None));
                open.push(path);
            } else {
                found.push((path.clone(), Some(fs::read(&path).unwrap())));
            }
        }
    }
    found.sort();
    found
}

/// A store with its marker and topics.
fn store_in(parent: &Path) -> PathBuf {
    let store = parent.join("store");
    fs::create_dir(&store).unwrap();
    fs::write(store.join("mem-store.yaml"), "{}\n").unwrap();
    fs::write(store.join("topics.yaml"), TOPICS).unwrap();
    store
}

#[test]
fn a_report_handed_over_after_the_writes_leaves_the_store_as_it_was() {
    let work = tempfile::tempdir().unwrap();
    let store = store_in(work.path());
    // a POSIX path with exactly two leading slashes names the same folder but Python words it differently, so the
    // report is handed over after the writes
    let odd = PathBuf::from(format!("/{}", store.display()));
    let source = work.path().join("old");
    fs::create_dir_all(source.join("knowledge/computing")).unwrap();
    fs::write(source.join("knowledge/computing/a.md"), NOTE).unwrap();
    let before = tree(&store);
    let env = Env::default();
    let group = || Some("0".repeat(32));
    let call = Request {
        env: &env,
        store: &odd,
        source: source.to_str().unwrap(),
        dry_run: false,
        overwrite: false,
        with_sources: false,
        research_data: false,
        cwd: None,
        scratch_parent: work.path(),
        new_group: &group,
    };
    let outcome = import_notes(&call);
    assert!(matches!(outcome, Outcome::Defer(_)), "{outcome:?}");
    // the notes and files are back as they were; the index is rebuilt from them, like `mem import-recover` does
    let after: Vec<_> = tree(&store)
        .into_iter()
        .filter(|(path, bytes)| {
            bytes.is_some()
                && !path.starts_with(store.join(".import-recovery"))
                && path.file_name() != Some(std::ffi::OsStr::new("README.md"))
        })
        .collect();
    assert_eq!(after, before);
    assert!(!store.join(".import-recovery/journal.json").exists());
    for (path, bytes) in tree(&store) {
        let text = String::from_utf8_lossy(bytes.as_deref().unwrap_or_default()).into_owned();
        assert!(!text.contains("attention-replaces-recurrence"), "{path:?}");
    }
}
