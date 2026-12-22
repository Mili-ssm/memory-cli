use super::{Journal, Watched, watch, watch_folder};
use std::fs;
use std::path::{Path, PathBuf};

/// The rows the Python `Journal` writes for the same actions (`tests/parity/test_corroborate_state_cli.py` proves it
/// and undoes them), with the temporary folder as `<ROOT>` and `/` as the separator.
const GOLDEN: &str =
    include_str!("../../../../../../tests/parity/corroborate_journal.golden.jsonl");

#[test]
fn the_rows_and_the_saved_copy_are_those_python_writes() {
    let temp = tempfile::tempdir().unwrap();
    let (run, gmem) = (temp.path().join("run"), temp.path().join("gmem"));
    fs::create_dir(&run).unwrap();
    fs::create_dir(&gmem).unwrap();
    let (a, b) = (gmem.join("a.md"), gmem.join("b.md"));
    fs::write(&a, "one\n").unwrap();
    let mut journal = Journal::new(&run);

    let before = watch_folder(&gmem);
    fs::write(&a, "two\n").unwrap();
    fs::write(&b, "new\n").unwrap();
    fs::write(gmem.join(".curation-log"), "x\n").unwrap();
    journal.commit("write_global", before).unwrap();
    let before = watch(std::slice::from_ref(&a));
    fs::write(&a, "three\n").unwrap();
    journal.commit("merge", before).unwrap();
    let before = watch(std::slice::from_ref(&b));
    fs::remove_file(&b).unwrap();
    journal.commit("cases", before).unwrap();

    let written = fs::read_to_string(run.join("journal.jsonl")).unwrap();
    let root = temp.path().to_str().unwrap().replace('\\', "\\\\");
    assert_eq!(
        written.replace(&root, "<ROOT>").replace("\\\\", "/"),
        GOLDEN
    );
    assert_eq!(copies(&run), [b"one\n"]);
}

/// The texts of the saved copies of `run`.
fn copies(run: &Path) -> Vec<Vec<u8>> {
    fs::read_dir(run.join("before"))
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect()
}

#[test]
fn the_saved_copy_is_named_by_the_hash_of_its_path_as_python_names_it() {
    let run = tempfile::tempdir().unwrap();
    let path = PathBuf::from("/nonexistent/gmem/a.md");
    let before = Watched {
        files: vec![(path, Some(b"one\n".to_vec()))],
        folder: None,
    };
    Journal::new(run.path()).commit("merge", before).unwrap();
    // hashlib.sha1(b"/nonexistent/gmem/a.md").hexdigest()[:16]
    let name = "b2ae7ab027ad42d0";
    assert_eq!(
        fs::read(run.path().join("before").join(name)).unwrap(),
        b"one\n"
    );
}

#[test]
fn a_record_that_was_there_but_not_watched_is_not_journaled_as_created() {
    let temp = tempfile::tempdir().unwrap();
    let (a, b) = (temp.path().join("a.md"), temp.path().join("b.md"));
    fs::write(&a, "one\n").unwrap();
    fs::write(&b, "old\n").unwrap();
    let before = watch(std::slice::from_ref(&a));
    fs::write(&a, "two\n").unwrap();
    Journal::new(temp.path()).commit("merge", before).unwrap();
    let rows = fs::read_to_string(temp.path().join("journal.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1, "{rows}");
}
