use super::{Change, require_writable, write_logged};
use std::path::Path;

fn change(dir: &Path, name: &str, old: &str, new: &str) -> Change {
    std::fs::write(dir.join(name), old).expect("file");
    Change {
        path: dir.join(name),
        old: old.as_bytes().to_vec(),
        new: new.as_bytes().to_vec(),
    }
}

fn text(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).expect("read")
}

#[test]
fn every_file_is_swapped_after_the_log_line() {
    let dir = tempfile::tempdir().expect("dir");
    let changes = [
        change(dir.path(), "a", "1", "2"),
        change(dir.path(), "b", "3", "4"),
    ];
    let log = dir.path().join("log");
    let write_log = || std::fs::write(&log, "undo\n");
    write_logged(&changes, &log, &write_log).expect("written");
    assert_eq!(
        (text(dir.path(), "a"), text(dir.path(), "b")),
        ("2".into(), "4".into())
    );
    assert_eq!(text(dir.path(), "log"), "undo\n");
}

#[test]
fn a_file_changed_since_it_was_read_stops_everything_and_the_log_goes_back() {
    let dir = tempfile::tempdir().expect("dir");
    let changes = [
        change(dir.path(), "a", "1", "2"),
        change(dir.path(), "b", "3", "4"),
    ];
    let log = dir.path().join("log");
    std::fs::write(&log, "before\n").expect("log");
    let write_log = || {
        // the log line lands, and the second file changes meanwhile
        std::fs::write(&log, "before\nundo\n")?;
        std::fs::write(dir.path().join("b"), "other")
    };
    let refusal = write_logged(&changes, &log, &write_log).expect_err("refused");
    assert_eq!(
        refusal,
        "b changed since it was read, so nothing was written: run the command again"
    );
    assert_eq!(
        (text(dir.path(), "a"), text(dir.path(), "b")),
        ("1".into(), "other".into())
    );
    assert_eq!(text(dir.path(), "log"), "before\n");
}

/// A folder holding `b`, closed for writing (Unix mode bits); `None` for a process that may write anyway, such as
/// root, which cannot show the failure.
#[cfg(unix)]
fn closed_folder(parent: &Path) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let folder = parent.join("closed");
    std::fs::create_dir(&folder).expect("folder");
    std::fs::write(folder.join("b"), "3").expect("b");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).expect("mode");
    let probe = folder.join("probe");
    if std::fs::write(&probe, "").is_ok() {
        std::fs::remove_file(probe).expect("probe");
        return None;
    }
    Some(folder)
}

#[cfg(unix)]
#[test]
fn a_later_file_that_cannot_be_written_puts_the_swapped_ones_and_the_log_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let Some(closed) = closed_folder(dir.path()) else {
        return;
    };
    let first = change(dir.path(), "a", "1", "2");
    let second = Change {
        path: closed.join("b"),
        old: b"3".to_vec(),
        new: b"4".to_vec(),
    };
    let log = dir.path().join("log");
    let write_log = || std::fs::write(&log, "undo\n");
    let refusal = write_logged(&[first, second], &log, &write_log).expect_err("refused");
    assert!(refusal.contains("Permission denied"), "{refusal}");
    assert_eq!(text(dir.path(), "a"), "1", "the swapped file is back");
    assert!(!log.exists(), "a log that did not exist is removed again");
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).expect("mode");
}

#[test]
fn a_file_or_folder_that_cannot_be_written_is_named() {
    let dir = tempfile::tempdir().expect("dir");
    let ok = change(dir.path(), "a", "1", "2");
    assert!(require_writable(&[ok]).is_ok());
    let gone = Change {
        path: dir.path().join("nothing/b"),
        old: Vec::new(),
        new: Vec::new(),
    };
    assert_eq!(
        require_writable(&[gone]).expect_err("locked"),
        "not writable: b"
    );
}

#[cfg(unix)]
#[test]
fn a_file_in_a_folder_closed_for_writing_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let Some(closed) = closed_folder(dir.path()) else {
        return;
    };
    let inside = Change {
        path: closed.join("b"),
        old: Vec::new(),
        new: Vec::new(),
    };
    let result = require_writable(&[inside]);
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).expect("mode");
    assert_eq!(result.expect_err("locked"), "not writable: b");
}
