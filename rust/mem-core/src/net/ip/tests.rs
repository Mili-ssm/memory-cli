use super::*;
use crate::net::resolver::typed;

/// The rows below are text; the production function takes a typed address.
fn is_public(text: &str) -> bool {
    typed(text, 0).is_some_and(|address| super::is_public(address.ip()))
}

/// `(address, public)`: one row per rule of `web._public`.
const CLASSES: &[(&str, bool)] = &[
    ("8.8.8.8", true),
    ("93.184.216.34", true),
    ("0.0.0.0", false),
    ("10.1.2.3", false),
    ("127.0.0.1", false),
    ("169.254.169.254", false),
    ("172.16.0.1", false),
    ("172.32.0.1", true),
    ("192.168.1.1", false),
    ("192.0.0.8", false),
    ("192.0.0.9", true),   // 3.12.4+: PCP anycast is global
    ("192.0.0.10", true),  // and TURN anycast
    ("192.0.0.11", false), // the rest of 192.0.0.0/24
    ("192.0.0.170", false),
    ("198.18.0.1", false),
    ("198.51.100.7", false),
    ("203.0.113.9", false),
    ("100.64.0.1", false), // shared address space: neither private nor global
    ("100.127.255.255", false),
    ("100.128.0.0", true),
    ("224.0.0.1", false), // multicast
    ("239.255.255.255", false),
    ("240.0.0.1", false),
    ("255.255.255.255", false),
    ("::1", false),
    ("::", false),
    ("::2", false), // IPv4-compatible form: refused whole
    ("fe80::1", false),
    ("fc00::1", false),
    ("fd12:3456::1", false),
    ("2001:db8::1", false),
    ("2001::1", false),      // 2001::/23 minus the exceptions
    ("2001:1::1", true),     // exception
    ("2001:1::2", true),     // exception
    ("2001:1::3", false),    // not an exception
    ("2001:3::1", true),     // AS112-v6 and friends
    ("2001:4:112::1", true), // exception
    ("2001:20::1", true),    // exception
    ("2001:30::1", true),    // exception
    ("2606:4700:4700::1111", true),
    ("2a00:1450:4001::1", true),
    ("2002:808:808::", false), // 6to4 is private as a network
    ("3fff::1", false),
    ("100::1", false),
    ("64:ff9b:1::1", false),
    ("5f00::1", false), // stricter than 3.12 and 3.15
    ("fec0::1", false), // site-local: stricter than 3.12 and 3.15
    ("febf::1", false), // fe80::/10 ends here
    ("fe80::1", false),
    ("0:0:0:ffff::1", false), // SIIT, ::ffff:0:0:0/96: stricter
    ("0:0:0:fffe::1", true),
    ("ff02::1", false),
    ("ff00::", false),
];

#[test]
fn every_address_class_is_read_as_python_reads_it() {
    for (address, public) in CLASSES {
        assert_eq!(is_public(address), *public, "{address}");
    }
}

/// `(address, public)`: the IPv4 an IPv6 address carries decides.
const EMBEDDED: &[(&str, bool)] = &[
    ("::ffff:8.8.8.8", true),
    ("::ffff:808:808", true),
    ("::ffff:127.0.0.1", false),
    ("::ffff:7f00:1", false),
    ("::ffff:100.64.0.1", false),
    ("::ffff:224.0.0.1", false),
    ("::ffff:192.0.0.9", true),
    ("64:ff9b::8.8.8.8", true), // NAT64 over a public IPv4
    ("64:ff9b::7f00:1", false),
    ("64:ff9b::a00:1", false),
    ("64:ff9b::808:808", true),
    ("::808:808", false), // IPv4-compatible
    ("2002:7f00:1::", false),
    ("2002:808:808::", false),
    ("2001:0:808:808:0:0:f7f7:f7f7", false), // Teredo: 2001::/32 is inside 2001::/23
    ("2001:0:7f00:1::", false),
];

#[test]
fn an_embedded_ipv4_address_is_checked_too() {
    for (address, public) in EMBEDDED {
        assert_eq!(is_public(address), *public, "{address}");
    }
}

#[test]
fn a_zone_id_is_split_off_before_the_address_is_read() {
    assert!(!is_public("fe80::1%eth0"));
    assert!(is_public("2606:4700:4700::1111%eth0"));
    assert!(is_public("8.8.8.8%anything"));
    assert!(
        is_public("2606:4700:4700::1111%"),
        "Python splits at the first % and does not look at the zone"
    );
    assert!(!is_public("10.0.0.1%x"));
}

#[test]
fn text_python_does_not_read_as_an_address_is_not_public() {
    for text in [
        "",
        " ",
        "1.2.3",
        "1.2.3.4.5",
        "01.2.3.4",
        "1.2.3.256",
        "+1.2.3.4",
        "1.2.3.4 ",
        "０.0.0.0",
        "0x7f.0.0.1",
        "127.1",
        "2130706433",
        ":::",
        "::1::",
        "1:2:3:4:5:6:7:8:9",
        "::g",
        "12345::",
        "::ffff:1.2.3",
        ":1::2",
        "1::2:",
        "[::1]",
        "example.com",
        "::1\n",
        "%eth0",
    ] {
        assert!(!is_public(text), "{text:?}");
    }
}

#[test]
fn ipv6_text_is_read_like_ipaddress() {
    assert_eq!(parse_v6("::"), Some(0));
    assert_eq!(parse_v6("::1"), Some(1));
    assert_eq!(parse_v6("1::"), Some(1 << 112));
    assert_eq!(
        parse_v6("1:2:3:4:5:6:7:8"),
        Some(0x0001_0002_0003_0004_0005_0006_0007_0008)
    );
    assert_eq!(parse_v6("::ffff:1.2.3.4"), Some(0xffff_0102_0304));
    assert_eq!(
        parse_v6("A:B::C"),
        Some(0x000a_000b_0000_0000_0000_0000_0000_000c)
    );
    assert_eq!(
        parse_v6("1:2:3:4:5:6:7::"),
        Some(0x0001_0002_0003_0004_0005_0006_0007_0000)
    );
    assert_eq!(
        parse_v6("1:2:3:4:5:6:7::8"),
        None,
        "`::` must stand for at least one group"
    );
    assert_eq!(
        parse_v6("1:2:3:4:5:6:1.2.3.4"),
        Some(0x0001_0002_0003_0004_0005_0006_0102_0304)
    );
}
