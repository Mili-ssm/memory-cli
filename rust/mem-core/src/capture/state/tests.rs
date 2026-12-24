use super::*;

const NOW: f64 = 1_734_000_000.25;
/// What Python's `capture/state.py` wrote (`tests/parity/test_capture_run_cli.py` checks that it still does).
const SESSION: &str = include_str!("../../../tests/golden/capture/state/session.json");
const SWEPT: &str = include_str!("../../../tests/golden/capture/state/swept.json");
const AFTER_SWEEP: &str =
    include_str!("../../../tests/golden/capture/state/session-after-sweep.json");
const SWEEP_DAY: &str = include_str!("../../../tests/golden/capture/state/sweep-day.json");

fn data() -> tempfile::TempDir {
    tempfile::tempdir().expect("temp dir")
}

fn put(path: &Path, text: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("file");
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).expect("a state file")
}

#[test]
fn session_and_sweep_files_are_the_ones_python_writes() {
    let dir = data();
    let path = session_path(dir.path(), "s1");
    let first = Session {
        offset: 12,
        attempts: 1,
    };
    save_session(dir.path(), "s1", first, NOW).expect("saved");
    assert_eq!(text(&path), SESSION);
    save_swept_size(dir.path(), "s1", 345, NOW).expect("saved");
    assert_eq!(text(&path), SWEPT);
    let next = Session {
        offset: 20,
        attempts: 0,
    };
    save_session(dir.path(), "s1", next, NOW).expect("saved");
    assert_eq!(text(&path), AFTER_SWEEP);
    note_sweep(dir.path(), NOW).expect("noted");
    note_sweep(dir.path(), NOW).expect("noted");
    assert_eq!(
        text(&capture_dir(dir.path()).join(SWEEP_DAY_NAME)),
        SWEEP_DAY
    );
}

#[test]
fn what_python_wrote_reads_back() {
    let dir = data();
    put(&session_path(dir.path(), "s1"), AFTER_SWEEP.as_bytes());
    assert_eq!(
        read_session(dir.path(), "s1").expect("read"),
        Session {
            offset: 20,
            attempts: 0
        }
    );
    assert_eq!(swept_size(dir.path(), "s1"), Ok(Some(345)));
    put(
        &capture_dir(dir.path()).join(SWEEP_DAY_NAME),
        SWEEP_DAY.as_bytes(),
    );
    assert_eq!(sweeps_today(dir.path(), NOW), Ok(2));
    assert_eq!(sweeps_today(dir.path(), NOW + 86_400.0), Ok(0));
}

/// The key is a hash of the resolved path, so the golden value is a POSIX one.
#[cfg(unix)]
#[test]
fn a_transcript_python_excluded_is_excluded() {
    let dir = data();
    let golden = include_str!("../../../tests/golden/capture/state/excluded.json");
    let transcript = Path::new("/nonexistent-capture/é.jsonl");
    exclude(dir.path(), transcript).expect("excluded");
    assert_eq!(text(&capture_dir(dir.path()).join(EXCLUDED_NAME)), golden);
    assert_eq!(is_excluded(dir.path(), transcript), Ok(true));
    assert_eq!(
        is_excluded(dir.path(), Path::new("/nonexistent-capture/other")),
        Ok(false)
    );
}

#[test]
fn an_odd_session_file_reads_as_a_new_session() {
    for body in [
        &b"[1]"[..],
        br#"{"offset": -3, "attempts": true, "swept_size": "x"}"#,
        br#"{"offset": 1.5, "attempts": null}"#,
    ] {
        let dir = data();
        put(&session_path(dir.path(), "s"), body);
        assert_eq!(
            read_session(dir.path(), "s"),
            Ok(Session::default()),
            "{body:?}"
        );
        assert!(matches!(swept_size(dir.path(), "s"), Ok(None | Some(0))));
        put(&capture_dir(dir.path()).join(SWEEP_DAY_NAME), body);
        assert_eq!(sweeps_today(dir.path(), NOW), Ok(0));
    }
}

#[test]
fn a_session_file_that_cannot_be_read_is_not_offset_zero() {
    let dir = data();
    let path = session_path(dir.path(), "s");
    fs::create_dir_all(&path).expect("a folder where the file is");
    assert!(read_session(dir.path(), "s").is_err());
    assert!(swept_size(dir.path(), "s").is_err());
    fs::remove_dir(&path).expect("removed");
    for body in [&b"{"[..], b"\xff\xfe"] {
        put(&path, body);
        assert!(read_session(dir.path(), "s").is_err(), "{body:?}");
        assert!(save_session(dir.path(), "s", Session::default(), NOW).is_err());
        assert!(save_swept_size(dir.path(), "s", 1, NOW).is_err());
        assert_eq!(fs::read(&path).expect("kept"), body);
    }
}

#[test]
fn a_sweep_count_that_cannot_be_read_is_neither_zero_nor_overwritten() {
    let dir = data();
    let path = capture_dir(dir.path()).join(SWEEP_DAY_NAME);
    put(&path, b"{");
    assert!(sweeps_today(dir.path(), NOW).is_err());
    assert!(note_sweep(dir.path(), NOW).is_err());
    assert_eq!(fs::read(&path).expect("kept"), b"{");
}

#[test]
fn an_exclusion_registry_that_cannot_be_read_fails_closed() {
    let dir = data();
    assert_eq!(exclusions(dir.path()), Ok(BTreeSet::new()));
    let file = capture_dir(dir.path()).join(EXCLUDED_NAME);
    for body in [
        &b""[..],
        b"{",
        b"[]",
        b"\xff",
        br#"{"transcripts": 1}"#,
        br#"{"transcripts": [1]}"#,
        br"{}",
    ] {
        put(&file, body);
        assert_eq!(
            exclusions(dir.path()),
            Err(ExclusionRegistryError),
            "{body:?}"
        );
        assert!(exclude(dir.path(), Path::new("t")).is_err());
        assert_eq!(fs::read(&file).expect("kept"), body);
    }
    fs::remove_file(&file).expect("removed");
    fs::create_dir(&file).expect("a folder where the registry is");
    assert_eq!(exclusions(dir.path()), Err(ExclusionRegistryError));
}

#[test]
fn old_and_surplus_run_folders_go() {
    let dir = data();
    for name in ["a", "b", "c"] {
        fs::create_dir(dir.path().join(name)).expect("run folder");
    }
    fs::write(dir.path().join("file"), "").expect("a file stays");
    let left = || fs::read_dir(dir.path()).expect("read").count();
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs_f64();
    prune_runs(dir.path(), 2, 14, now);
    assert_eq!(left(), 3);
    prune_runs(dir.path(), 2, 14, now + 15.0 * 86_400.0);
    assert_eq!(left(), 1);
}
