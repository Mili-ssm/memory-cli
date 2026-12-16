//! `web._checked_address` and `web._resolve`: the URL a fetch may connect to, and the address it is pinned to.

use std::fmt;
use std::net::{IpAddr, SocketAddr};

use super::ip;
use super::resolver::Resolver;
use super::url::{self, Split};

/// Python's `FetchRefusedError` (the URL or the address is not allowed) and `FetchFailedError` (the name did not
/// resolve). The `Display` text is Python's message wherever Python has one.
#[derive(Debug, PartialEq, Eq)]
pub enum GuardError {
    Refused(String),
    Failed(String),
}

impl fmt::Display for GuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Refused(text) | Self::Failed(text)) = self;
        f.write_str(text)
    }
}

fn refused(text: &str) -> GuardError {
    GuardError::Refused(text.to_owned())
}

/// The target of one hop: what Python's `_checked_address` returns, with the checked address first of the lookup. The
/// transport builds its connection and its request from these accessors alone and never parses the URL again.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    parts: Split,
    host: String,
    port: u16,
    address: SocketAddr,
    target: String,
}

impl Checked {
    /// Python's `parts.hostname`: lowercase, brackets removed.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port, the scheme's default where the URL has none (or 0).
    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// The first address the resolver gave (scope id kept); every one passed the check (unless the host is allowed).
    /// Connect to this and to nothing else.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// The scheme, lowercase: `http` or `https`.
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.parts.scheme
    }

    /// The `Host` header: the netloc as written (no userinfo: those URLs are refused).
    #[must_use]
    pub fn host_header(&self) -> &str {
        &self.parts.netloc
    }

    /// The name TLS verifies the certificate against: the host.
    #[must_use]
    pub fn server_name(&self) -> &str {
        &self.host
    }

    /// The request target as Python sends it: the path (or `/`), then `?query` when the query is not empty, never the
    /// fragment. Free of bytes in `[\x00-\x20\x7f]` and of non-ASCII characters (checked in [`checked_address`]).
    #[must_use]
    pub fn request_target(&self) -> &str {
        &self.target
    }
}

/// `urlunsplit(("", "", path or "/", query, ""))`; a path of `//...` gets another `//` in front, as Python does.
fn request_target(parts: &Split) -> String {
    let path = if parts.path.is_empty() {
        "/"
    } else {
        &parts.path
    };
    let prefix = if path.starts_with("//") { "//" } else { "" };
    let query = if parts.query.is_empty() { "" } else { "?" };
    format!("{prefix}{path}{query}{}", parts.query)
}

/// What `http.client` raises on: a byte in `[\x00-\x20\x7f]` (`InvalidURL`) or a non-ASCII character
/// (`UnicodeEncodeError`).
fn sendable(target: &str) -> bool {
    target
        .chars()
        .all(|c| c.is_ascii() && !c.is_ascii_control() && c != ' ')
}

/// A host the port hands to the resolver: letters, digits, `.`, `-` and `_`. Anything else (a percent escape, a
/// `\`, punctuation Python would pass on) is refused here, because the system resolver may read it differently.
fn plain_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// A bracketed host: an IPv6 address without a `%zone` (the guard never connects through a zone it did not resolve).
fn ipv6_literal(host: &str) -> bool {
    ip::parse_v6(host).is_some()
}

/// `_checked_address(url, hop, allowed)`: http(s) only, no credentials, a good port, and an address that is public (or
/// a host of `allowed` on the first hop). `allowed` holds lowercase host names.
///
/// # Errors
///
/// [`GuardError::Refused`] for the URL or the address, [`GuardError::Failed`] for a lookup that failed or came back
/// empty.
pub fn checked_address(
    url: &str,
    hop: usize,
    allowed: &[String],
    resolver: &dyn Resolver,
) -> Result<Checked, GuardError> {
    let parts =
        url::split(url, "").map_err(|e| GuardError::Refused(format!("invalid URL: {e}")))?;
    let info = parts.host_info();
    if !matches!(parts.scheme.as_str(), "http" | "https") || info.hostname.is_empty() {
        return Err(refused("only http and https URLs are fetched"));
    }
    if info.userinfo {
        return Err(refused("a URL with credentials is refused"));
    }
    let port = match info.port {
        None => 0,
        Some(text) => url::parse_port(text).ok_or_else(|| refused("bad port"))?,
    };
    // `parts.port or default`: a port of 0 is as good as none
    let port = if port == 0 {
        if parts.scheme == "https" { 443 } else { 80 }
    } else {
        port
    };
    let host = info.hostname.clone();
    let well_formed = if info.bracketed {
        ipv6_literal(&host)
    } else {
        plain_host(&host)
    };
    if !well_formed {
        return Err(refused("unsupported host form"));
    }
    let target = request_target(&parts);
    if !sendable(&target) {
        return Err(refused("invalid URL: bad character in the request target"));
    }
    let allow = hop == 0 && allowed.contains(&host);
    let address = resolve(&host, port, allow, resolver)?;
    Ok(Checked {
        parts,
        host,
        port,
        address,
        target,
    })
}

/// `_resolve`: the first address of the host; every address must be public unless the host is allowed.
fn resolve(
    host: &str,
    port: u16,
    allow: bool,
    resolver: &dyn Resolver,
) -> Result<SocketAddr, GuardError> {
    let addresses = resolver
        .resolve(host, port)
        .map_err(|why| GuardError::Failed(format!("cannot resolve {host}: {why}")))?;
    let first = addresses
        .first()
        .ok_or_else(|| GuardError::Failed(format!("no address for {host}")))?;
    if !allow && !addresses.iter().all(|a| public(a.ip())) {
        return Err(GuardError::Refused(format!(
            "{host} resolves to a non-public address"
        )));
    }
    Ok(*first)
}

/// The verdict on one address: public, as `ip::is_public` says.
#[cfg(not(feature = "loopback-seam"))]
fn public(address: IpAddr) -> bool {
    ip::is_public(address)
}

/// The test build: the seam may also admit a loopback address.
#[cfg(feature = "loopback-seam")]
fn public(address: IpAddr) -> bool {
    ip::is_public(address) || seam::admits(address)
}

#[cfg(feature = "loopback-seam")]
mod seam;

#[cfg(test)]
mod tests;
