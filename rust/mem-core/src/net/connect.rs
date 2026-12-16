//! Where the transport gets its bytes from: a [`Connector`] opens one connection to a checked address (never to a
//! host name, so no second lookup can happen), with TLS when a server name is given. The real one is [`Direct`]
//! (`TcpStream` + rustls); the HTTP client and its tests only know the trait, so they run against in-memory fakes.
//!
//! No proxy: nothing here reads a proxy environment variable (Python's pinned connection ignores them too; a test
//! looks for their names in this folder), and there is no connection pool: every call opens a fresh connection that the caller drops after the
//! response.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

mod deadline;
mod tls;

/// A byte stream the client can write the request to and read the response from.
pub trait Stream: Read + Write {}

impl<T: Read + Write> Stream for T {}

/// Opens connections for the HTTP client.
pub trait Connector {
    /// A connection to `address`: `timeout` bounds the connect and every later read and write of the stream
    /// (Python's per-socket-operation timeout) and `deadline` bounds them all together: no operation, TLS handshake
    /// included, runs past it (it fails with `TimedOut`). With `tls_name`, the TLS handshake runs against that server name and
    /// a certificate that does not verify for it is an error: there is no way to skip the verification.
    ///
    /// # Errors
    ///
    /// The connect, the name or the handshake failed.
    fn connect(
        &self,
        address: SocketAddr,
        tls_name: Option<&str>,
        timeout: Duration,
        deadline: Instant,
    ) -> io::Result<Box<dyn Stream>>;
}

/// The real connector: a TCP connection to the address, wrapped in rustls (bundled roots, TLS 1.2 and 1.3) for HTTPS.
#[derive(Debug, Default, Clone, Copy)]
pub struct Direct;

impl Connector for Direct {
    fn connect(
        &self,
        address: SocketAddr,
        tls_name: Option<&str>,
        timeout: Duration,
        deadline: Instant,
    ) -> io::Result<Box<dyn Stream>> {
        let connect_timeout = deadline::clamp(timeout, deadline)?;
        let tcp = deadline::Bounded::new(
            TcpStream::connect_timeout(&address, connect_timeout)?,
            timeout,
            deadline,
        );
        match tls_name {
            None => Ok(Box::new(tcp)),
            Some(name) => tls::wrap(tcp, name),
        }
    }
}

#[cfg(test)]
mod tests;
