//! The hook's standard input, as `hooks/input.py::read_stdin` takes it: read until end of file or the deadline, and
//! what is left unread when the deadline passes is the host's business. `session-index status` ignores the bytes
//! ([`drain_stdin`]); the full `session-index` keeps them ([`read_stdin`]). The wait itself is the behaviour: a host
//! that leaves the pipe open costs the hook this long.

use std::io::Read;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// `STDIN_DEADLINE` of `hooks/input.py`: a host that leaves stdin open must not hang the session.
pub(crate) const DEADLINE: Duration = Duration::from_secs(2);
/// `_CHUNK` of `hooks/input.py`.
const CHUNK: usize = 65536;

/// Reads standard input to its end, or for `deadline`, and returns what arrived by then. The reader thread is left
/// blocked when the deadline passes: the process ends right after, which ends it. A closed or unreadable input is
/// no input.
pub(crate) fn read_stdin(deadline: Duration) -> Vec<u8> {
    let chunks = Arc::new(Mutex::new(Vec::new()));
    let (done, finished) = mpsc::channel();
    let shared = Arc::clone(&chunks);
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buffer = vec![0; CHUNK];
        loop {
            match stdin.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
    let _ = finished.recv_timeout(deadline);
    let mut held = chunks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::mem::take(&mut *held)
}

/// `bytes.decode("utf-8-sig", errors="replace")`.
pub(super) fn decode(raw: &[u8]) -> String {
    let body = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    String::from_utf8_lossy(body).into_owned()
}

/// [`read_stdin`] for a handler that ignores the bytes.
pub(crate) fn drain_stdin(deadline: Duration) {
    let _ = read_stdin(deadline);
}
