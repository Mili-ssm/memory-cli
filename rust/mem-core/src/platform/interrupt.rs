//! A background driver that is interrupted ends the session it started (`core/headless.py` `run_raw`:
//! `except BaseException: kill_and_reap(process); raise`).
//!
//! The session leads its own process group, so Ctrl+C never reaches it: the driver has to notice the interrupt and
//! kill it. A driver's run entry calls [`install`] once; the handler only stores the signal number in an atomic
//! flag. `capture::wait_all` reads the flag at every poll (kills the tree, reaps, returns [`Interrupted`]), no new
//! child starts while it is set (`capture::run_captured`, `driver::mem_child`), and the driver unwinds through its
//! normal return path, so locks and credential copies are released as Python's `finally` blocks do.
//!
//! Python dies at once on SIGTERM and SIGHUP and leaves the session running; covering them is an improvement. A
//! second signal ends the process at once by the default action. A signal ignored when the process started
//! (`nohup`) stays ignored. The foreground `mem` never installs this, so its flag stays unset.
//!
//! Windows: console control events (Ctrl+C, Ctrl+Break, close, logoff, shutdown) map to SIGINT, SIGINT, SIGHUP and
//! SIGTERM numbers. Windows ends the process as soon as the handler of the last three returns, so the handler, which
//! runs on a thread of its own, waits there while the driver kills its session and exits. A console that started this process with Ctrl+C ignored cannot be told apart.

use std::error::Error;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

/// The signal that interrupted the driver; 0 while none did.
static FLAG: AtomicI32 = AtomicI32::new(0);

/// The error of a wait or a start cut short by an interrupt; tell it from an I/O error with [`of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interrupted(pub i32);

impl fmt::Display for Interrupted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "interrupted by {}", name(self.0))
    }
}

impl Error for Interrupted {}

/// The signal that interrupted the run, if one did.
#[must_use]
pub fn requested() -> Option<i32> {
    match FLAG.load(Ordering::SeqCst) {
        0 => None,
        signal => Some(signal),
    }
}

/// `Err(error)` when an interrupt is pending: the guard before starting a child.
///
/// # Errors
/// An `io::Error` that [`of`] recognizes.
pub fn check() -> io::Result<()> {
    requested().map_or(Ok(()), |signal| Err(error(signal)))
}

/// The I/O error that carries an interrupt.
#[must_use]
pub fn error(signal: i32) -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, Interrupted(signal))
}

/// The signal an error carries, when it is an interrupt.
#[must_use]
pub fn of(error: &io::Error) -> Option<i32> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Interrupted>())
        .map(|interrupted| interrupted.0)
}

/// The conventional shell exit code of a run ended by `signal`.
#[must_use]
pub const fn exit_code(signal: i32) -> i32 {
    128 + signal
}

/// `SIGINT`, `SIGTERM`, `SIGHUP` as the line on stderr names them.
#[must_use]
pub const fn name(signal: i32) -> &'static str {
    match signal {
        SIGHUP => "SIGHUP",
        SIGINT => "SIGINT",
        SIGTERM => "SIGTERM",
        _ => "a signal",
    }
}

/// Records `signal` in `flag`; false when one was already recorded (a second signal: the caller falls back to the
/// default action). The handler's whole logic, apart from the OS call.
fn record(flag: &AtomicI32, signal: i32) -> bool {
    flag.compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// Puts the handlers in place, once per process. Call it at the start of a driver's run, before it starts anything.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(os::install);
}

#[cfg(unix)]
mod os {
    use super::{FLAG, SIGHUP, SIGINT, SIGTERM, record};

    extern "C" fn handle(signal: libc::c_int) {
        if !record(&FLAG, signal) {
            // SAFETY: `signal`, `raise` and `_exit`-free default actions are async-signal-safe.
            #[expect(unsafe_code, reason = "signal handler: only async-signal-safe calls")]
            unsafe {
                libc::signal(signal, libc::SIG_DFL);
                libc::raise(signal);
            }
        }
    }

    pub(super) fn install() {
        for signal in [SIGINT, SIGTERM, SIGHUP] {
            // SAFETY: a zeroed `sigaction` is valid; the handler only does async-signal-safe work.
            #[expect(unsafe_code, reason = "FFI call to sigaction")]
            unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                libc::sigaction(signal, std::ptr::null(), &raw mut old);
                if old.sa_sigaction == libc::SIG_IGN {
                    continue; // ignored at the start (`nohup`): stays ignored
                }
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handle as *const () as usize;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&raw mut action.sa_mask);
                libc::sigaction(signal, &raw const action, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(windows)]
mod os {
    use super::{FLAG, SIGHUP, SIGINT, SIGTERM, record};
    use std::sync::atomic::AtomicI32;
    use std::time::Duration;
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, SetConsoleCtrlHandler,
    };

    /// How long the handler holds back the end of the process; Windows itself allows about five seconds.
    const GRACE: Duration = Duration::from_secs(10);

    /// The signal number of a console control event.
    pub(super) const fn signal_of(event: u32) -> i32 {
        match event {
            CTRL_C_EVENT | CTRL_BREAK_EVENT => SIGINT,
            CTRL_CLOSE_EVENT => SIGHUP,
            _ => SIGTERM,
        }
    }

    /// Nonzero: handled (the first event). Zero on a second one: the next handler, the default, ends the process.
    pub(super) fn on_event(flag: &AtomicI32, event: u32) -> i32 {
        i32::from(record(flag, signal_of(event)))
    }

    /// Whether Windows ends the process when the handler of `event` returns (close, logoff, shutdown).
    pub(super) const fn ends_the_process(event: u32) -> bool {
        !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT)
    }

    extern "system" fn handle(event: u32) -> i32 {
        let handled = on_event(&FLAG, event);
        if handled != 0 && ends_the_process(event) {
            std::thread::sleep(GRACE); // the driver's exit cuts it short
        }
        handled
    }

    pub(super) fn install() {
        // SAFETY: plain FFI call adding a handler that only touches an atomic.
        #[expect(unsafe_code, reason = "FFI call into the Windows console API")]
        unsafe {
            SetConsoleCtrlHandler(Some(handle), 1)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_signal_is_kept_and_a_second_is_refused() {
        let flag = AtomicI32::new(0);
        assert!(record(&flag, SIGTERM));
        assert!(!record(&flag, SIGINT));
        assert_eq!(flag.load(Ordering::SeqCst), SIGTERM);
    }

    #[test]
    fn an_interrupt_is_told_apart_from_an_io_error() {
        assert_eq!(of(&error(SIGINT)), Some(SIGINT));
        assert_eq!(of(&io::Error::from(io::ErrorKind::Interrupted)), None);
        assert_eq!(of(&io::Error::other("x")), None);
        assert_eq!(exit_code(SIGINT), 130);
        assert_eq!(exit_code(SIGTERM), 143);
        assert_eq!(exit_code(SIGHUP), 129);
    }

    #[test]
    fn nothing_is_pending_in_a_process_that_installed_nothing() {
        assert_eq!(requested(), None);
        assert!(check().is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn console_events_map_to_signals_and_a_second_one_is_not_handled() {
        use windows_sys::Win32::System::Console::CTRL_C_EVENT;
        assert_eq!(os::signal_of(CTRL_C_EVENT), SIGINT);
        assert_eq!(os::signal_of(2), SIGHUP);
        assert_eq!(os::signal_of(6), SIGTERM);
        assert!(!os::ends_the_process(CTRL_C_EVENT));
        assert!(os::ends_the_process(2) && os::ends_the_process(6));
        let flag = AtomicI32::new(0);
        assert_eq!(os::on_event(&flag, CTRL_C_EVENT), 1);
        assert_eq!(os::on_event(&flag, CTRL_C_EVENT), 0);
    }
}
