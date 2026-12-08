//! A child that stands in for an `exec` (Rust port only; Python replaces the process, so it needs none of this).
//!
//! With `exec` the caller's signals reach the engine itself. With a child they must still do: Ctrl+C and Ctrl+\ go
//! to the whole foreground group, so the child has them already and the parent only has to survive them (a no-op
//! handler, never `SIG_IGN`, which the child would inherit across `exec`); `SIGTERM` and `SIGHUP` go to the parent
//! alone and are forwarded; on Linux the child gets `SIGKILL` when the parent dies, so not even `kill -9` leaves it
//! writing. When the child dies by a signal the parent dies by the same one, as the caller would have seen it.

use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};

/// The child's pid once it is known; 0 before.
static CHILD: AtomicI32 = AtomicI32::new(0);
/// A forwarded signal that arrived before the pid was known.
static EARLY: AtomicI32 = AtomicI32::new(0);

const IGNORED_HERE: [libc::c_int; 2] = [libc::SIGINT, libc::SIGQUIT];
const FORWARDED: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGHUP];

extern "C" fn nothing(_signal: libc::c_int) {}

extern "C" fn forward(signal: libc::c_int) {
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 {
        // SAFETY: `kill` is async-signal-safe and takes plain integers.
        #[expect(unsafe_code, reason = "signal handler: only async-signal-safe calls")]
        unsafe {
            libc::kill(pid, signal);
        }
    } else {
        EARLY.store(signal, Ordering::SeqCst);
    }
}

fn install(signal: libc::c_int, handler: extern "C" fn(libc::c_int)) -> libc::sigaction {
    // SAFETY: a zeroed `sigaction` is valid; the handler only does async-signal-safe work.
    #[expect(unsafe_code, reason = "FFI call to sigaction")]
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&raw mut action.sa_mask);
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, &raw const action, &raw mut old);
        old
    }
}

/// The dispositions found before `spawn_relayed`, put back on drop.
pub struct Relay(Vec<(libc::c_int, libc::sigaction)>);

impl Drop for Relay {
    fn drop(&mut self) {
        CHILD.store(0, Ordering::SeqCst);
        for (signal, old) in &self.0 {
            // SAFETY: restores a disposition `sigaction` returned.
            #[expect(unsafe_code, reason = "FFI call to sigaction")]
            unsafe {
                libc::sigaction(*signal, old, std::ptr::null_mut());
            }
        }
    }
}

/// Spawns `command` with the signal relay in place; keep the `Relay` until the child is reaped.
///
/// # Errors
/// When the child cannot be started.
pub fn spawn_relayed(command: &mut Command) -> io::Result<(Child, Relay)> {
    EARLY.store(0, Ordering::SeqCst);
    let mut olds = Vec::new();
    for signal in IGNORED_HERE {
        olds.push((signal, install(signal, nothing)));
    }
    for signal in FORWARDED {
        olds.push((signal, install(signal, forward)));
    }
    let relay = Relay(olds);
    #[cfg(target_os = "linux")]
    {
        // SAFETY: only `prctl`, which is async-signal-safe, runs between `fork` and `exec`.
        #[expect(unsafe_code, reason = "pre_exec runs after fork")]
        unsafe {
            command.pre_exec(|| {
                rustix::process::set_parent_process_death_signal(Some(
                    rustix::process::Signal::KILL,
                ))
                .map_err(io::Error::from)
            });
        }
    }
    let child = command.spawn()?;
    CHILD.store(child.id().cast_signed(), Ordering::SeqCst);
    let early = EARLY.swap(0, Ordering::SeqCst);
    if early != 0 {
        forward(early);
    }
    Ok((child, relay))
}

/// The code to end with for a finished child. A child killed by a signal makes this process die by that signal
/// (default disposition, then `raise`), so the caller sees what `exec` would have shown; only when that fails is it
/// `128 + signal`, as a shell reports it.
#[must_use]
pub fn end_like(status: ExitStatus) -> Option<i32> {
    if let Some(code) = status.code() {
        return Some(code);
    }
    let signal = status.signal()?;
    // SAFETY: plain libc calls on a signal number the kernel reported.
    #[expect(unsafe_code, reason = "FFI calls to re-raise a signal")]
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut set);
        libc::sigaddset(&raw mut set, signal);
        libc::sigprocmask(libc::SIG_UNBLOCK, &raw const set, std::ptr::null_mut());
        libc::raise(signal);
    }
    Some(128 + signal) // still alive: the signal did not end this process
}
