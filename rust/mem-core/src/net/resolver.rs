//! The name lookup the guard asks for. The real one (libc `getaddrinfo`, in `platform`) comes with the transport; the
//! guard and its tests only know this trait.

use std::net::SocketAddr;

/// A name lookup: the addresses of a host in the order the system gives them, typed (an IPv6 scope id kept, so no text
/// round trip can turn an address into a host name again), or the text of the failure (what Python prints after
/// `cannot resolve <host>: `).
pub trait Resolver {
    /// # Errors
    ///
    /// The system's error text.
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String>;
}

/// Test-only: text to a typed address, for the corpus and the unit tests that keep their rows as text. A `%zone`
/// becomes the scope id (the number, else 1). Production code never goes through text.
#[cfg(test)]
#[must_use]
pub fn typed(text: &str, port: u16) -> Option<SocketAddr> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV6};

    let (bare, zone) = text
        .split_once('%')
        .map_or((text, None), |(a, z)| (a, Some(z)));
    Some(match super::ip::parse(bare)? {
        super::ip::Ip::V4(v4) => SocketAddr::new(Ipv4Addr::from(v4).into(), port),
        super::ip::Ip::V6(v6) => {
            let scope = zone.map_or(0, |z| z.parse().unwrap_or(1));
            SocketAddrV6::new(Ipv6Addr::from(v6), port, 0, scope).into()
        }
    })
}

/// A resolver for tests, shaped like the Python corpus generator's: an IP literal resolves to itself, and a few
/// host name prefixes pick a canned answer.
///
/// | host | answer |
/// |---|---|
/// | `fail.*` | the error `[Errno -2] Name or service not known` |
/// | `empty.*` | no address |
/// | `private.*` | `10.0.0.1` |
/// | `v6private.*` | `fd00::1` |
/// | `mixed.*` | `93.184.216.34`, then `10.0.0.1` |
/// | an IP literal (a `%zone` allowed) | itself |
/// | anything else | `93.184.216.34` |
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub struct FakeResolver;

#[cfg(test)]
impl Resolver for FakeResolver {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        let answer = |addresses: &[&str]| {
            Ok(addresses
                .iter()
                .map(|a| typed(a, port).expect("a canned address"))
                .collect())
        };
        if let Some(literal) = typed(host, port) {
            return Ok(vec![literal]);
        }
        if host.starts_with("fail.") {
            Err("[Errno -2] Name or service not known".to_owned())
        } else if host.starts_with("empty.") {
            answer(&[])
        } else if host.starts_with("private.") {
            answer(&["10.0.0.1"])
        } else if host.starts_with("v6private.") {
            answer(&["fd00::1"])
        } else if host.starts_with("mixed.") {
            answer(&["93.184.216.34", "10.0.0.1"])
        } else {
            answer(&["93.184.216.34"])
        }
    }
}
