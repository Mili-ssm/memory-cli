use super::{Journal, before_name, watch, watch_folder};
use std::fs;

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
    journal.commit("write_global", before, Some(&gmem)).unwrap();
    let before = watch(std::slice::from_ref(&a));
    fs::write(&a, "three\n").unwrap();
    journal.commit("merge", before, None).unwrap();
    let before = watch(std::slice::from_ref(&b));
    fs::remove_file(&b).unwrap();
    journal.commit("cases", before, None).unwrap();

    let written = fs::read_to_string(run.join("journal.jsonl")).unwrap();
    let root = temp.path().to_str().unwrap().replace('\\', "\\\\");
    assert_eq!(
        written.replace(&root, "<ROOT>").replace("\\\\", "/"),
        GOLDEN
    );
    let copies: Vec<_> = fs::read_dir(run.join("before"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(copies, [before_name(a.to_str().unwrap())]);
    assert_eq!(
        fs::read(run.join("before").join(&copies[0])).unwrap(),
        b"one\n"
    );
}
