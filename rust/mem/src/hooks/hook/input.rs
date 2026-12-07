//! The hook's standard input, as `hooks/input.py::read_stdin` takes it: read until end of file or the deadline, and
//! what is left unread when the deadline passes is the host's business. Nothing here keeps the bytes (no 11a handler
//! uses them); the wait itself is the behaviour: a host that leaves the pipe open costs the hook this long.

use std::io::sink;
use std::sync::mpsc;
use std::time::Duration;

/// `STDIN_DEADLINE` of `hooks/input.py`: a host that leaves stdin open must not hang the session.
pub(crate) const DEADLINE: Duration = Duration::from_secs(2);

/// Reads standard input to its end, or for `deadline`. The reader thread is left blocked when the deadline passes:
/// the process ends right after, which ends it. A closed or unreadable input is no input.
pub(crate) fn drain_stdin(deadline: Duration) {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut sink());
        let _ = done.send(());
    });
    let _ = finished.recv_timeout(deadline);
}
