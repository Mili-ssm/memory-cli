//! Building blocks of the `fetch-sources` transport: URL splitting and joining with
//! Python's `urllib.parse` semantics, the address guard of `memory_cli/research/web.py`, the `Resolver` the guard
//! asks for addresses (the real one is `platform::resolver`), a `Connector` (TCP and rustls) and a one-request HTTP/1.1
//! client over it (`http`), and the redirect loop `fetch_raw` over all of them (`fetch`).
//!
//! Security rule (kill criterion): the guard never accepts a URL or an address that Python refuses. Where exact
//! emulation costs more than it is worth, the port refuses more (a non-ASCII host, a `\` in the authority, a host
//! outside letters, digits, `.`, `-` and `_`, a `%zone` on a bracketed host, a path or query that `http.client` would
//! not send); the shared corpus test lists those extra refusals. The IPv6 table adds `5f00::/16`, `fec0::/10` and
//! `::ffff:0:0:0/96` to Python's.
//!
//! The API is typed end to end: a [`resolver::Resolver`] answers with `SocketAddr`s (scope ids kept), the guard judges
//! the `IpAddr` and returns a [`guard::Checked`] whose accessors give everything the transport needs (address, `Host`
//! header, request target, TLS name). No address travels as text, because std's `ToSocketAddrs` on a string falls back
//! to a DNS lookup of whatever it cannot parse.
//!
//! Known residual risks (the same gaps as Python): an address that only carries a private IPv4 address through a
//! tunnel prefix the guard cannot know (ISATAP `::5efe:a.b.c.d`, a NAT64 prefix other than `64:ff9b::/96`) is judged
//! by its IPv6 class alone; a single-label host (`intranet`) may resolve through the machine's search domains to a
//! private address, which the guard then refuses only if that address is non-public.

pub mod connect;
pub mod fetch;
pub mod guard;
pub mod http;
pub mod ip;
pub mod resolver;
pub mod url;

#[cfg(test)]
mod corpus;
