//! The system's name lookup for the `fetch-sources` transport: `socket.getaddrinfo(host, port, type=SOCK_STREAM)` of
//! `research/web.py` `_resolve`, as libc's `getaddrinfo` (Unix) or `GetAddrInfoW` (Windows) with family `AF_UNSPEC`,
//! socket type `SOCK_STREAM` and no flags.
//!
//! Every answer comes back, in the system's order, and none is filtered by family: the guard judges them all. An
//! IPv6 answer keeps its flow info and scope id. An answer of any other family is an error, because the guard could
//! not judge it (never skipped). std's `ToSocketAddrs` is not used: a host name it can parse as an IP address would
//! skip the system lookup.

use std::net::SocketAddr;

use crate::net::resolver::Resolver;

/// The real resolver.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        lookup(host, port)
    }
}

/// Python's `str(socket.gaierror(code, text))`.
fn gai_error(code: i64, text: &str) -> String {
    format!("[Errno {code}] {text}")
}

#[cfg(unix)]
use unix::lookup;
#[cfg(windows)]
use windows::lookup;

#[cfg(unix)]
mod unix {
    use std::ffi::{CStr, CString};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};

    use super::gai_error;

    pub(super) fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        let name = CString::new(host).map_err(|_| "embedded null character".to_owned())?;
        let service = CString::new(port.to_string()).expect("digits hold no NUL");
        // SAFETY: a zeroed `addrinfo` is valid (null pointers, zero numbers).
        #[expect(unsafe_code, reason = "FFI: libc getaddrinfo hints")]
        let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
        hints.ai_family = libc::AF_UNSPEC;
        hints.ai_socktype = libc::SOCK_STREAM;
        let mut found: *mut libc::addrinfo = std::ptr::null_mut();
        // SAFETY: both strings are NUL-terminated and outlive the call; `hints` and `found` are valid for it.
        #[expect(unsafe_code, reason = "FFI: libc getaddrinfo")]
        let code = unsafe {
            libc::getaddrinfo(
                name.as_ptr(),
                service.as_ptr(),
                &raw const hints,
                &raw mut found,
            )
        };
        if code != 0 {
            return Err(failure(code));
        }
        let mut out = Vec::new();
        let mut result = Ok(());
        let mut node = found;
        while !node.is_null() {
            // SAFETY: `node` is a live element of the list `getaddrinfo` returned, freed only below.
            #[expect(unsafe_code, reason = "FFI: walk the getaddrinfo list")]
            let info = unsafe { &*node };
            match address(info) {
                Ok(a) => out.push(a),
                Err(why) => {
                    result = Err(why);
                    break;
                }
            }
            node = info.ai_next;
        }
        // SAFETY: `found` came from a successful `getaddrinfo` and is freed once; no reference outlives this.
        #[expect(unsafe_code, reason = "FFI: libc freeaddrinfo")]
        unsafe {
            libc::freeaddrinfo(found);
        }
        result.map(|()| out)
    }

    fn failure(code: libc::c_int) -> String {
        // SAFETY: `gai_strerror` returns a static NUL-terminated string.
        #[expect(unsafe_code, reason = "FFI: libc gai_strerror")]
        let text = unsafe { CStr::from_ptr(libc::gai_strerror(code)) };
        gai_error(i64::from(code), &text.to_string_lossy())
    }

    fn address(info: &libc::addrinfo) -> Result<SocketAddr, String> {
        let unsupported = || "unsupported address family".to_owned();
        if info.ai_addr.is_null() {
            return Err(unsupported());
        }
        // SAFETY: `ai_addr` points to a `sockaddr_in` or `sockaddr_in6` as `ai_family` says (and is only read as
        // that); the pointer is not necessarily aligned for it, so the read is unaligned.
        #[expect(unsafe_code, reason = "FFI: read the sockaddr getaddrinfo built")]
        unsafe {
            match info.ai_family {
                libc::AF_INET if info.ai_addrlen as usize >= size_of::<libc::sockaddr_in>() => {
                    let raw = info.ai_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    let ip = Ipv4Addr::from(u32::from_be(raw.sin_addr.s_addr));
                    Ok(SocketAddrV4::new(ip, u16::from_be(raw.sin_port)).into())
                }
                libc::AF_INET6 if info.ai_addrlen as usize >= size_of::<libc::sockaddr_in6>() => {
                    let raw = info.ai_addr.cast::<libc::sockaddr_in6>().read_unaligned();
                    let ip = Ipv6Addr::from(raw.sin6_addr.s6_addr);
                    let port = u16::from_be(raw.sin6_port);
                    Ok(SocketAddrV6::new(ip, port, raw.sin6_flowinfo, raw.sin6_scope_id).into())
                }
                _ => Err(unsupported()),
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
    use std::sync::Once;

    use windows_sys::Win32::Networking::WinSock::{
        ADDRINFOW, AF_INET, AF_INET6, AF_UNSPEC, FreeAddrInfoW, GetAddrInfoW, SOCK_STREAM,
        SOCKADDR_IN, SOCKADDR_IN6, WSADATA, WSAStartup,
    };

    use super::gai_error;

    /// Winsock must be started before the first lookup (std does it for its own sockets only on their first use).
    fn start_winsock() {
        static START: Once = Once::new();
        START.call_once(|| {
            // SAFETY: a zeroed `WSADATA` is valid and only written to; version 2.2.
            #[expect(unsafe_code, reason = "FFI: WSAStartup")]
            unsafe {
                let mut data: WSADATA = std::mem::zeroed();
                WSAStartup(0x0202, &raw mut data);
            }
        });
    }

    pub(super) fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        start_winsock();
        let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
        if host.contains('\0') {
            return Err("embedded null character".to_owned());
        }
        let (name, service) = (wide(host), wide(&port.to_string()));
        // SAFETY: a zeroed `ADDRINFOW` is valid (null pointers, zero numbers).
        #[expect(unsafe_code, reason = "FFI: GetAddrInfoW hints")]
        let mut hints: ADDRINFOW = unsafe { std::mem::zeroed() };
        hints.ai_family = i32::from(AF_UNSPEC);
        hints.ai_socktype = SOCK_STREAM;
        let mut found: *mut ADDRINFOW = std::ptr::null_mut();
        // SAFETY: both strings are NUL-terminated UTF-16 and outlive the call; `hints` and `found` are valid for it.
        #[expect(unsafe_code, reason = "FFI: GetAddrInfoW")]
        let code = unsafe {
            GetAddrInfoW(
                name.as_ptr(),
                service.as_ptr(),
                &raw const hints,
                &raw mut found,
            )
        };
        if code != 0 {
            // Python's `gaierror` on Windows: `[Errno 11001] getaddrinfo failed` (the WSA code, one text).
            return Err(gai_error(i64::from(code), "getaddrinfo failed"));
        }
        let mut out = Vec::new();
        let mut result = Ok(());
        let mut node = found;
        while !node.is_null() {
            // SAFETY: `node` is a live element of the list `GetAddrInfoW` returned, freed only below.
            #[expect(unsafe_code, reason = "FFI: walk the GetAddrInfoW list")]
            let info = unsafe { &*node };
            match address(info) {
                Ok(a) => out.push(a),
                Err(why) => {
                    result = Err(why);
                    break;
                }
            }
            node = info.ai_next;
        }
        // SAFETY: `found` came from a successful `GetAddrInfoW` and is freed once.
        #[expect(unsafe_code, reason = "FFI: FreeAddrInfoW")]
        unsafe {
            FreeAddrInfoW(found);
        }
        result.map(|()| out)
    }

    fn address(info: &ADDRINFOW) -> Result<SocketAddr, String> {
        let unsupported = || "unsupported address family".to_owned();
        if info.ai_addr.is_null() {
            return Err(unsupported());
        }
        // SAFETY: `ai_addr` points to a `SOCKADDR_IN` or `SOCKADDR_IN6` as `ai_family` says; read unaligned.
        #[expect(unsafe_code, reason = "FFI: read the sockaddr GetAddrInfoW built")]
        unsafe {
            match info.ai_family {
                f if f == i32::from(AF_INET) && info.ai_addrlen >= size_of::<SOCKADDR_IN>() => {
                    let raw = info.ai_addr.cast::<SOCKADDR_IN>().read_unaligned();
                    let ip = Ipv4Addr::from(u32::from_be(raw.sin_addr.S_un.S_addr));
                    Ok(SocketAddrV4::new(ip, u16::from_be(raw.sin_port)).into())
                }
                f if f == i32::from(AF_INET6) && info.ai_addrlen >= size_of::<SOCKADDR_IN6>() => {
                    let raw = info.ai_addr.cast::<SOCKADDR_IN6>().read_unaligned();
                    let ip = Ipv6Addr::from(raw.sin6_addr.u.Byte);
                    let scope = raw.Anonymous.sin6_scope_id;
                    Ok(
                        SocketAddrV6::new(
                            ip,
                            u16::from_be(raw.sin6_port),
                            raw.sin6_flowinfo,
                            scope,
                        )
                        .into(),
                    )
                }
                _ => Err(unsupported()),
            }
        }
    }
}

#[cfg(test)]
mod tests;
