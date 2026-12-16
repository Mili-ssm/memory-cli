//! rustls with the `ring` provider, the bundled Mozilla roots and the default protocol versions. The certificate is
//! always verified against the server name the guard returned; there is no configuration that turns it off.

use std::io::{self, Read, Write};
use std::sync::Arc;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::Stream;
use super::deadline::Bounded;

fn config() -> io::Result<Arc<ClientConfig>> {
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    // `ring` has no post-quantum key exchange, which is what the deprecation says; the owner chose `ring` (2026-12-16).
    #[expect(
        deprecated,
        reason = "ring offers no post-quantum groups; chosen on purpose"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

pub(super) fn wrap(tcp: Bounded, name: &str) -> io::Result<Box<dyn Stream>> {
    let server_name = ServerName::try_from(name.to_owned()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid TLS server name {name:?}"),
        )
    })?;
    let connection = ClientConnection::new(config()?, server_name).map_err(io::Error::other)?;
    Ok(Box::new(Tls(StreamOwned::new(connection, tcp))))
}

/// The TLS stream, with Python's `suppress_ragged_eofs`: a server that closes without `close_notify` ends the body
/// as plain EOF (the framing of the response still tells a truncated body from a whole one).
struct Tls(StreamOwned<ClientConnection, Bounded>);

impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            other => other,
        }
    }
}

impl Write for Tls {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
