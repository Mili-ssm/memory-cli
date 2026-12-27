//! `mem-<driver> --self-check` through the built binaries: it passes where `mem` is beside the driver and `git` is on
//! `PATH`, says why where they are not, and leaves nothing behind.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const DRIVERS: [&str; 6] = [
    env!("CARGO_BIN_EXE_mem-auto"),
    env!("CARGO_BIN_EXE_mem-corroborate"),
    env!("CARGO_BIN_EXE_mem-integrate"),
    env!("CARGO_BIN_EXE_mem-research"),
    env!("CARGO_BIN_EXE_mem-settle"),
    env!("CARGO_BIN_EXE_mem-synthesize"),
];

/// `binary --self-check` with `home` as home and `tmp` as temporary folder.
fn self_check(binary: &Path, home: &Path, tmp: &Path, path: &std::ffi::OsStr) -> Output {
    let mut command = Command::new(binary);
    command
        .arg("--self-check")
        .current_dir(home)
        .stdin(Stdio::null())
        .env_clear()
        .env("PATH", path);
    for name in ["HOME", "USERPROFILE", "LOCALAPPDATA", "XDG_CONFIG_HOME"] {
        command.env(name, home);
    }
    for name in ["TMPDIR", "TMP", "TEMP"] {
        command.env(name, tmp);
    }
    if let Some(system) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", system);
    }
    command.output().expect("the binary runs")
}

fn entries(folder: &Path) -> usize {
    std::fs::read_dir(folder).expect("listed").count()
}

#[test]
fn every_driver_passes_and_leaves_nothing_behind() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for binary in DRIVERS {
        let (home, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let done = self_check(Path::new(binary), home.path(), tmp.path(), &path);
        let said = String::from_utf8_lossy(&done.stdout).into_owned()
            + &String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(0), "{binary}: {said}");
        assert!(
            said.ends_with("self-check passed\n") || said.ends_with("self-check passed\r\n"),
            "{said}"
        );
        assert!(said.contains("claude: "), "{said}");
        assert_eq!(
            (entries(home.path()), entries(tmp.path())),
            (0, 0),
            "{said}"
        );
    }
}

#[test]
fn a_missing_git_or_mem_fails_the_check_and_says_why() {
    let (home, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let binary = Path::new(DRIVERS[0]);
    let alone = tempfile::tempdir().unwrap();
    let copied = alone.path().join(binary.file_name().unwrap());
    std::fs::copy(binary, &copied).unwrap();
    for (binary, path, why) in [
        (
            binary,
            "",
            "self-check failed: git is not in an absolute PATH entry: install git",
        ),
        (
            copied.as_path(),
            "",
            "self-check failed: no `mem` beside this program",
        ),
    ] {
        let done = self_check(binary, home.path(), tmp.path(), path.as_ref());
        let said = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.status.code(), Some(1), "{said}");
        assert!(
            said.lines()
                .last()
                .is_some_and(|line| line.starts_with(why)),
            "{said}"
        );
        assert_eq!(entries(tmp.path()), 0, "{said}");
    }
}
