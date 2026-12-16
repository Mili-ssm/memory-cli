use std::net::SocketAddr;

use super::*;

#[test]
fn localhost_resolves_to_loopback_addresses_with_the_port_given() {
    let found = SystemResolver
        .resolve("localhost", 8123)
        .expect("localhost resolves");
    assert_ne!(found.len(), 0);
    for address in found {
        assert!(address.ip().is_loopback(), "{address}");
        assert_eq!(address.port(), 8123);
    }
}

#[test]
fn an_ip_literal_resolves_to_itself_through_the_system_lookup() {
    let found = SystemResolver
        .resolve("127.0.0.1", 80)
        .expect("a literal resolves");
    assert_eq!(
        found,
        vec!["127.0.0.1:80".parse::<SocketAddr>().expect("an address")]
    );
}

#[test]
fn a_host_with_a_nul_is_an_error_not_a_lookup_of_its_prefix() {
    assert!(SystemResolver.resolve("a\0b", 80).is_err());
}

#[test]
fn the_failure_text_is_pythons_gaierror_text() {
    assert_eq!(
        gai_error(-2, "Name or service not known"),
        "[Errno -2] Name or service not known"
    );
}
