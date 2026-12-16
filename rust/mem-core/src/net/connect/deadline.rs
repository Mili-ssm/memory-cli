//! The socket under the TLS layer, bounded by a total deadline. Per-operation socket timeouts alone let a server
//! stall one fetch for ever (a TLS record dripped a byte per timeout lives inside one `read` of rustls): before
//! every read and write the socket timeout is cut to the time left, and past the deadline the operation fails with
//! `TimedOut` without touching the socket.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// `timeout`, or the time left until `deadline` when that is shorter.
///
/// # Errors
///
/// `TimedOut` when the deadline has passed.
pub(super) fn clamp(timeout: Duration, deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the total time limit passed",
        ));
    }
    Ok(timeout.min(left))
}

/// A socket timeout surfaces as `WouldBlock` on Unix and `TimedOut` on Windows; callers see `TimedOut`.
fn timed_out(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::WouldBlock {
        return io::Error::new(io::ErrorKind::TimedOut, error);
    }
    error
}

/// A `TcpStream` whose every operation is bounded by both the per-operation timeout and the total deadline.
pub(super) struct Bounded {
    tcp: TcpStream,
    timeout: Duration,
    deadline: Instant,
}

impl Bounded {
    pub(super) const fn new(tcp: TcpStream, timeout: Duration, deadline: Instant) -> Self {
        Self {
            tcp,
            timeout,
            deadline,
        }
    }
}

impl Read for Bounded {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp
            .set_read_timeout(Some(clamp(self.timeout, self.deadline)?))?;
        self.tcp.read(buf).map_err(timed_out)
    }
}

impl Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp
            .set_write_timeout(Some(clamp(self.timeout, self.deadline)?))?;
        self.tcp.write(buf).map_err(timed_out)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}
