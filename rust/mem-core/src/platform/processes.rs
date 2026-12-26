//! Detached children and killing a process tree, which differ between Unix and Windows
//! (`platform/processes.py`).
//!
//! Unix: a child detached with `setsid` leads its own session and process group, and `killpg` takes the whole
//! tree. Windows: `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` detaches the child from the console, and
//! `CREATE_BREAKAWAY_FROM_JOB` takes it out of the host's job object, which would otherwise kill it when the host
//! closes the job (stage 0 of ADR 0059, task 0a). A job that forbids breakaway makes `CreateProcess` fail with
//! access denied, so `spawn_detached` retries once without the flag. `kill_tree` runs `taskkill /T /F`, which
//! walks the parent links, and falls back to the process itself; a grandchild whose parent already exited is not
//! reached.
//!
//! `parent_executable` reads `/proc` and answers only on Linux. `catchable_signals` is not ported.

use super::{LINUX, WINDOWS};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const TASKKILL_TIMEOUT: Duration = Duration::from_secs(10);
/// `winerror` of a `CreateProcess` refused by the job (`ERROR_ACCESS_DENIED`).
const ACCESS_DENIED: i32 = 5;

const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// `detached_kwargs` on Windows: the creation flags that start the child outside the caller's console and job.
/// `breakaway = false` leaves out `CREATE_BREAKAWAY_FROM_JOB`.
#[must_use]
pub const fn detached_flags(breakaway: bool) -> u32 {
    let flags = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
    if breakaway {
        flags | CREATE_BREAKAWAY_FROM_JOB
    } else {
        flags
    }
}

/// The retry rule of `popen_detached`: `spawn(true)`, and on Windows an access-denied failure (a job that forbids
/// breakaway) once more as `spawn(false)`; any other error propagates.
///
/// # Errors
/// The spawn error.
pub fn spawn_with_breakaway_fallback<T>(
    windows: bool,
    mut spawn: impl FnMut(bool) -> io::Result<T>,
) -> io::Result<T> {
    match spawn(true) {
        Err(error) if windows && error.raw_os_error() == Some(ACCESS_DENIED) => spawn(false),
        other => other,
    }
}

/// `popen_detached`: start `command` detached (`setsid` on Unix; console and job detached on Windows). The
/// caller sets arguments, environment and standard streams first.
///
/// # Errors
/// The spawn error.
pub fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        #[expect(
            unsafe_code,
            reason = "`pre_exec` is unsafe: the closure runs between fork and exec"
        )]
        // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                Ok(())
            });
        }
        command.spawn()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        spawn_with_breakaway_fallback(WINDOWS, |breakaway| {
            command.creation_flags(detached_flags(breakaway)).spawn()
        })
    }
}

/// The Unix half of `kill_tree`: `kill_group(pid)` is `killpg(pid, SIGKILL)`; a group already gone is not an
/// error, and neither is `PermissionDenied` unless `ignore_permission` is false.
///
/// # Errors
/// A `PermissionDenied` when it is not ignored, or any other error.
pub fn kill_group_with(
    ignore_permission: bool,
    kill_group: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    match kill_group() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && ignore_permission => {
            Ok(())
        }
        other => other,
    }
}

/// `kill_tree`: kill `process` and its descendants; a tree that is already gone is not an error. On Unix a
/// `PermissionDenied` is ignored too unless `ignore_permission` is false; Windows ignores every error.
///
/// Call it before reaping the child (`wait`): `killpg` targets the group id `process.id()`, which no other group
/// can take while a member lives, and a group that is gone answers `ESRCH`, ignored. Only a pid recycled into a
/// new group after the whole tree died and the child was reaped could be hit: Python's `Popen` has the same
/// window, and `Child` offers no way to know it was reaped.
///
/// # Errors
/// Only on Unix, as described: a `PermissionDenied` about a process that has exited is no error.
pub fn kill_tree(process: &mut Child, ignore_permission: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = WINDOWS;
        let pid = rustix::process::Pid::from_raw(process.id().cast_signed());
        let killed = kill_group_with(ignore_permission, || match pid {
            Some(pid) => rustix::process::kill_process_group(pid, rustix::process::Signal::KILL)
                .map_err(io::Error::from),
            None => Ok(()),
        });
        match killed {
            // macOS answers `EPERM`, not `ESRCH`, for a group whose members have all exited and wait to be reaped
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && matches!(process.try_wait(), Ok(Some(_))) =>
            {
                Ok(())
            }
            other => other,
        }
    }
    #[cfg(windows)]
    {
        let _ = ignore_permission;
        run_taskkill(process.id());
        let _ = process.kill(); // the child itself, when taskkill is missing or timed out
        Ok(())
    }
}

/// `taskkill /T /F /PID`, silent and bounded by `TASKKILL_TIMEOUT` (std has no timeout, so poll).
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only the Windows spawn fallback kills by taskkill"
    )
)]
fn run_taskkill(pid: u32) {
    let Ok(mut taskkill) = Command::new(system_program("taskkill"))
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return;
    };
    let deadline = Instant::now() + TASKKILL_TIMEOUT;
    while matches!(taskkill.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            let _ = taskkill.kill();
            let _ = taskkill.wait();
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `system_program`: the Windows system program `name` (`taskkill`) in `%SystemRoot%\System32`, never searched
/// for.
#[must_use]
pub fn system_program(name: &str) -> PathBuf {
    let root = ["SYSTEMROOT", "WINDIR"].iter().find_map(|variable| {
        std::env::var(variable)
            .ok()
            .filter(|value| !value.is_empty())
    });
    system_program_in(root.as_deref(), name)
}

/// [`system_program`] under the system folder `root` (`SYSTEMROOT`, else `WINDIR`; `C:\Windows` when neither is set).
#[must_use]
pub fn system_program_in(root: Option<&str>, name: &str) -> PathBuf {
    Path::new(root.unwrap_or(r"C:\Windows"))
        .join("System32")
        .join(format!("{name}.exe"))
}

/// `parent_executable`: the executable path of the parent process, read from `/proc` on Linux; `None` elsewhere
/// or when unreadable.
#[must_use]
pub fn parent_executable() -> Option<String> {
    #[cfg(unix)]
    {
        let ppid = rustix::process::Pid::as_raw(rustix::process::getppid()).cast_unsigned();
        parent_executable_with(LINUX, ppid, |path| std::fs::read_link(path))
    }
    #[cfg(not(unix))]
    {
        let _ = LINUX;
        None
    }
}

/// `parent_executable` with the system, the parent id and the `readlink` given.
pub fn parent_executable_with(
    linux: bool,
    ppid: u32,
    readlink: impl FnOnce(&str) -> io::Result<std::path::PathBuf>,
) -> Option<String> {
    if !linux {
        return None;
    }
    readlink(&format!("/proc/{ppid}/exe"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::process::Stdio;

    fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn test_detached_kwargs_on_windows_breaks_away_unless_told_not_to() {
        assert_eq!(detached_flags(true), 0x200 | 0x0800_0000 | 0x0100_0000);
        assert_eq!(detached_flags(false), 0x200 | 0x0800_0000);
    }

    fn denied() -> io::Error {
        io::Error::from_raw_os_error(ACCESS_DENIED)
    }

    #[test]
    fn test_popen_detached_retries_once_without_breakaway_when_the_job_denies_it() {
        let calls = RefCell::new(Vec::new());
        let done = spawn_with_breakaway_fallback(true, |breakaway| {
            calls.borrow_mut().push(breakaway);
            if calls.borrow().len() == 1 {
                Err(denied())
            } else {
                Ok("process")
            }
        });
        assert_eq!(done.unwrap(), "process");
        assert_eq!(*calls.borrow(), [true, false]);
    }

    #[test]
    fn test_popen_detached_does_not_retry_other_errors_or_other_systems() {
        let mut calls = 0;
        let refused: io::Result<()> = spawn_with_breakaway_fallback(false, |_| {
            calls += 1;
            Err(denied())
        });
        assert!(refused.is_err());
        assert_eq!(calls, 1);
        calls = 0;
        let other: io::Result<()> = spawn_with_breakaway_fallback(true, |_| {
            calls += 1;
            Err(io::Error::from_raw_os_error(2))
        });
        assert!(other.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn test_kill_tree_on_posix_kills_the_group_and_ignores_a_gone_one() {
        let seen = RefCell::new(0);
        kill_group_with(true, || {
            *seen.borrow_mut() += 1;
            Ok(())
        })
        .unwrap();
        kill_group_with(true, || Err(io::ErrorKind::NotFound.into())).unwrap();
        assert_eq!(*seen.borrow(), 1);
    }

    #[test]
    fn test_kill_tree_on_posix_ignores_permission_errors_only_when_asked() {
        let denied = || Err(io::ErrorKind::PermissionDenied.into());
        kill_group_with(true, denied).unwrap();
        assert_eq!(
            kill_group_with(false, denied).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn test_parent_executable_reads_the_proc_link_on_linux() {
        let seen = RefCell::new(String::new());
        let got = parent_executable_with(true, 42, |path| {
            *seen.borrow_mut() = path.to_owned();
            Ok("/opt/bin/claude".into())
        });
        assert_eq!(got.as_deref(), Some("/opt/bin/claude"));
        assert_eq!(*seen.borrow(), "/proc/42/exe");
    }

    #[test]
    fn test_parent_executable_is_none_when_the_link_is_unreadable() {
        let gone = parent_executable_with(true, 1, |_| Err(io::Error::other("gone")));
        assert_eq!(gone, None);
    }

    #[test]
    fn test_parent_executable_is_none_off_linux_without_reading_proc() {
        let got = parent_executable_with(false, 1, |_| panic!("no /proc here"));
        assert_eq!(got, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_parent_executable_of_the_test_process_is_readable() {
        // the parent (cargo, or a shell) is some executable: only the shape is known
        assert!(parent_executable().is_some_and(|path| path.starts_with('/')));
    }

    #[cfg(unix)]
    #[test]
    fn test_a_detached_child_leads_its_own_group_and_kill_tree_takes_its_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pid");
        let script = format!("sleep 60 & echo $! > '{}'; wait", marker.display());
        let mut command = Command::new("sh");
        command.args(["-c", &script]).stdout(Stdio::null());
        let mut parent = spawn_detached(&mut command).unwrap();
        wait_until(
            "the child never started its grandchild",
            Duration::from_secs(15),
            || {
                std::fs::read_to_string(&marker)
                    .is_ok_and(|text| text.trim().parse::<u32>().is_ok())
            },
        );
        let grandchild: i32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = rustix::process::Pid::from_raw(grandchild).unwrap();
        assert!(parent.try_wait().unwrap().is_none());
        // a new session: the child's group is its own pid, not ours
        let group = rustix::process::getpgid(Some(pid)).unwrap();
        assert_eq!(
            rustix::process::Pid::as_raw(Some(group)).cast_unsigned(),
            parent.id()
        );
        kill_tree(&mut parent, true).unwrap();
        parent.wait().unwrap();
        wait_until(
            "the grandchild outlived kill_tree",
            Duration::from_secs(15),
            || {
                // a killed process is a zombie until its parent (now init) reaps it: treat "zombie" as gone
                std::fs::read_to_string(format!("/proc/{grandchild}/stat")).map_or(true, |stat| {
                    stat.rsplit(')')
                        .next()
                        .is_some_and(|rest| rest.trim_start().starts_with('Z'))
                })
            },
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_a_detached_child_outlives_its_parent_and_kill_tree_takes_its_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pids");
        let script = format!(
            "$g = Start-Process ping -ArgumentList '-n','60','127.0.0.1' -PassThru -WindowStyle Hidden; \
             $g.Id | Out-File -Encoding ascii '{}'; Start-Sleep 60",
            marker.display()
        );
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-Command", &script])
            .stdout(Stdio::null());
        let mut parent = spawn_detached(&mut command).unwrap();
        wait_until(
            "the child never started its grandchild",
            Duration::from_secs(30),
            || {
                std::fs::read_to_string(&marker)
                    .is_ok_and(|text| text.trim().parse::<u32>().is_ok())
            },
        );
        let grandchild: u32 = std::fs::read_to_string(&marker)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(parent.try_wait().unwrap().is_none());
        kill_tree(&mut parent, true).unwrap();
        parent.wait().unwrap();
        // `taskkill /T /F` returns before a loaded runner has ended every process
        wait_until(
            "the grandchild outlived kill_tree",
            Duration::from_secs(15),
            || {
                let out = Command::new("tasklist")
                    .args(["/FI", &format!("PID eq {grandchild}")])
                    .output()
                    .unwrap();
                !String::from_utf8_lossy(&out.stdout).contains(&grandchild.to_string())
            },
        );
    }

    #[test]
    fn test_system_program_is_under_system32_whatever_the_path() {
        for root in [Some("D:/Win"), None] {
            let found = system_program_in(root, "taskkill");
            assert_eq!(
                found,
                Path::new(root.unwrap_or(r"C:\Windows"))
                    .join("System32")
                    .join("taskkill.exe")
            );
        }
    }
}
