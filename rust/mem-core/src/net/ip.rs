//! IP address parsing and classes as Python's `ipaddress` module reads them (`CPython` 3.12.12 and 3.15.2 agree on
//! every table below; three IPv6 prefixes are added on purpose, see `PRIVATE_V6`), and `web._public` on top of them.

use std::net::IpAddr;

/// An address with its prefix length: `(address, bits)`.
type Net4 = (u32, u32);
type Net6 = (u128, u32);

/// `_IPv4Constants._private_networks`.
const PRIVATE_V4: &[Net4] = &[
    (0x0000_0000, 8),  // 0.0.0.0/8
    (0x0A00_0000, 8),  // 10.0.0.0/8
    (0x7F00_0000, 8),  // 127.0.0.0/8
    (0xA9FE_0000, 16), // 169.254.0.0/16
    (0xAC10_0000, 12), // 172.16.0.0/12
    (0xC000_0000, 24), // 192.0.0.0/24
    (0xC000_00AA, 31), // 192.0.0.170/31
    (0xC000_0200, 24), // 192.0.2.0/24
    (0xC0A8_0000, 16), // 192.168.0.0/16
    (0xC612_0000, 15), // 198.18.0.0/15
    (0xC633_6400, 24), // 198.51.100.0/24
    (0xCB00_7100, 24), // 203.0.113.0/24
    (0xF000_0000, 4),  // 240.0.0.0/4
    (0xFFFF_FFFF, 32), // 255.255.255.255/32
];

/// `_IPv4Constants._private_networks_exceptions`: 192.0.0.9/32 and 192.0.0.10/32.
const PRIVATE_V4_EXCEPTIONS: &[Net4] = &[(0xC000_0009, 32), (0xC000_000A, 32)];

/// `_IPv4Constants._public_network` (shared address space: neither private nor global): 100.64.0.0/10.
const SHARED_V4: Net4 = (0x6440_0000, 10);

/// `_IPv4Constants._multicast_network`: 224.0.0.0/4.
const MULTICAST_V4: Net4 = (0xE000_0000, 4);

/// `_IPv6Constants._private_networks`, plus three the stricter side adds: `5f00::/16` (`SRv6` SIDs, in `CPython` from
/// 3.13.x but not in 3.15.2), `fec0::/10` (site-local) and `::ffff:0:0:0/96` (SIIT translation).
const PRIVATE_V6: &[Net6] = &[
    (1, 128),                                        // ::1/128
    (0, 128),                                        // ::/128
    (0x0000_0000_0000_0000_0000_ffff_0000_0000, 96), // ::ffff:0:0/96
    (0x0064_ff9b_0001_0000_0000_0000_0000_0000, 48), // 64:ff9b:1::/48
    (0x0100_0000_0000_0000_0000_0000_0000_0000, 64), // 100::/64
    (0x2001_0000_0000_0000_0000_0000_0000_0000, 23), // 2001::/23
    (0x2001_0db8_0000_0000_0000_0000_0000_0000, 32), // 2001:db8::/32
    (0x2002_0000_0000_0000_0000_0000_0000_0000, 16), // 2002::/16
    (0x3fff_0000_0000_0000_0000_0000_0000_0000, 20), // 3fff::/20
    (0xfc00_0000_0000_0000_0000_0000_0000_0000, 7),  // fc00::/7
    (0xfe80_0000_0000_0000_0000_0000_0000_0000, 10), // fe80::/10
    (0x5f00_0000_0000_0000_0000_0000_0000_0000, 16), // 5f00::/16
    (0xfec0_0000_0000_0000_0000_0000_0000_0000, 10), // fec0::/10 (site-local, deprecated)
    (0x0000_0000_0000_ffff_0000_0000_0000_0000, 96), // ::ffff:0:0:0/96 (SIIT)
];

/// `_IPv6Constants._private_networks_exceptions`.
const PRIVATE_V6_EXCEPTIONS: &[Net6] = &[
    (0x2001_0001_0000_0000_0000_0000_0000_0001, 128), // 2001:1::1/128
    (0x2001_0001_0000_0000_0000_0000_0000_0002, 128), // 2001:1::2/128
    (0x2001_0003_0000_0000_0000_0000_0000_0000, 32),  // 2001:3::/32
    (0x2001_0004_0112_0000_0000_0000_0000_0000, 48),  // 2001:4:112::/48
    (0x2001_0020_0000_0000_0000_0000_0000_0000, 28),  // 2001:20::/28
    (0x2001_0030_0000_0000_0000_0000_0000_0000, 28),  // 2001:30::/28
];

/// `web._NAT64`: `64:ff9b::/96`.
const NAT64: Net6 = (0x0064_ff9b_0000_0000_0000_0000_0000_0000, 96);

/// `web._V4_COMPATIBLE`: `::/96`.
const V4_COMPATIBLE: Net6 = (0, 96);

fn in4(ip: u32, (net, bits): Net4) -> bool {
    ip >> (32 - bits) == net >> (32 - bits)
}

fn in6(ip: u128, (net, bits): Net6) -> bool {
    ip >> (128 - bits) == net >> (128 - bits)
}

/// An address as `ipaddress.ip_address` reads it.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Ip {
    V4(u32),
    V6(u128),
}

/// `IPv4Address(text)`: four decimal octets, ASCII digits only, no leading zeros.
#[must_use]
pub fn parse_v4(text: &str) -> Option<u32> {
    let octets: Vec<&str> = text.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    let mut value = 0u32;
    for octet in octets {
        let digits = !octet.is_empty() && octet.bytes().all(|b| b.is_ascii_digit());
        if !digits || octet.len() > 3 || (octet != "0" && octet.starts_with('0')) {
            return None;
        }
        let number: u32 = octet.parse().ok()?;
        if number > 255 {
            return None;
        }
        value = value << 8 | number;
    }
    Some(value)
}

fn hextet(text: &str) -> Option<u128> {
    let valid = !text.is_empty() && text.len() <= 4 && text.bytes().all(|b| b.is_ascii_hexdigit());
    if valid {
        u128::from_str_radix(text, 16).ok()
    } else {
        None
    }
}

/// `IPv6Address(text)` without a scope id: `::` once, at most eight groups, an IPv4 tail allowed.
#[must_use]
pub fn parse_v6(text: &str) -> Option<u128> {
    let mut parts: Vec<String> = text.split(':').map(str::to_owned).collect();
    if parts.len() < 3 {
        return None;
    }
    if parts.last().is_some_and(|last| last.contains('.')) {
        let v4 = parse_v4(&parts.pop()?)?;
        parts.push(format!("{:x}", v4 >> 16));
        parts.push(format!("{:x}", v4 & 0xFFFF));
    }
    if parts.len() > 9 {
        return None;
    }
    let mut skip = None;
    for (index, part) in parts.iter().enumerate().take(parts.len() - 1).skip(1) {
        if part.is_empty() {
            if skip.is_some() {
                return None;
            }
            skip = Some(index);
        }
    }
    let (hi, lo) = if let Some(index) = skip {
        {
            let mut hi = index;
            let mut lo = parts.len() - index - 1;
            if parts[0].is_empty() {
                hi -= 1;
                if hi != 0 {
                    return None;
                }
            }
            if parts[parts.len() - 1].is_empty() {
                lo -= 1;
                if lo != 0 {
                    return None;
                }
            }
            if hi + lo > 7 {
                return None;
            }
            (hi, lo)
        }
    } else {
        if parts.len() != 8 || parts[0].is_empty() || parts[7].is_empty() {
            return None;
        }
        (8, 0)
    };
    let skipped = 8 - u32::try_from(hi + lo).ok()?;
    let mut value = 0u128;
    for part in &parts[..hi] {
        value = value << 16 | hextet(part)?;
    }
    value = value.checked_shl(16 * skipped).unwrap_or(0);
    for part in &parts[parts.len() - lo..] {
        value = value << 16 | hextet(part)?;
    }
    Some(value)
}

/// `ipaddress.ip_address(text)`: IPv4 first, then IPv6; no scope id (the caller splits it off).
#[must_use]
pub fn parse(text: &str) -> Option<Ip> {
    parse_v4(text)
        .map(Ip::V4)
        .or_else(|| parse_v6(text).map(Ip::V6))
}

/// `is_private` of an IPv4 address: in a private network and in none of its exceptions.
fn private_v4(ip: u32) -> bool {
    PRIVATE_V4.iter().any(|net| in4(ip, *net))
        && !PRIVATE_V4_EXCEPTIONS.iter().any(|net| in4(ip, *net))
}

fn private_v6(ip: u128) -> bool {
    PRIVATE_V6.iter().any(|net| in6(ip, *net))
        && !PRIVATE_V6_EXCEPTIONS.iter().any(|net| in6(ip, *net))
}

/// The low 32 bits of an IPv6 address, after `>> shift`.
fn low32(ip: u128, shift: u32) -> u32 {
    ((ip >> shift) & 0xFFFF_FFFF) as u32
}

fn global_v4(ip: u32) -> bool {
    !in4(ip, SHARED_V4) && !private_v4(ip)
}

fn global_v6(ip: u128) -> bool {
    if ip >> 32 == 0xFFFF {
        // an IPv4-mapped address takes the class of the IPv4 address it carries
        return global_v4(low32(ip, 0));
    }
    !private_v6(ip)
}

/// `web._embedded_v4`: the IPv4 addresses an IPv6 address carries (mapped, compatible, NAT64, 6to4, Teredo).
fn embedded_v4(ip: u128) -> Vec<u32> {
    let low = low32(ip, 0);
    let mut found = Vec::new();
    if ip >> 32 == 0xFFFF {
        found.push(low);
    }
    if in6(ip, NAT64) || in6(ip, V4_COMPATIBLE) {
        found.push(low);
    }
    if ip >> 112 == 0x2002 {
        found.push(low32(ip, 80));
    }
    if ip >> 96 == 0x2001_0000 {
        found.push(low32(ip, 64));
        found.push(!low);
    }
    found
}

fn public_v4(ip: u32) -> bool {
    global_v4(ip) && !in4(ip, MULTICAST_V4)
}

fn public_v6(ip: u128) -> bool {
    if !embedded_v4(ip).into_iter().all(public_v4) {
        return false;
    }
    if in6(ip, V4_COMPATIBLE) {
        return false; // deprecated form: when in doubt, refuse
    }
    global_v6(ip) && ip >> 120 != 0xFF
}

/// `web._public`: a global, non-multicast address whose embedded IPv4 addresses are public too. A scope id never
/// changes the class, so the address alone is judged.
#[must_use]
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => public_v4(u32::from(v4)),
        IpAddr::V6(v6) => public_v6(u128::from(v6)),
    }
}

#[cfg(test)]
mod tests;
