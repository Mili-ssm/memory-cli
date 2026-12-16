use super::*;
use crate::net::resolver::FakeResolver;

fn check(url: &str) -> Result<Checked, GuardError> {
    checked_address(url, 0, &[], &FakeResolver)
}

fn refusal(url: &str) -> String {
    check(url).expect_err(url).to_string()
}

#[test]
fn a_public_http_or_https_url_is_pinned_to_the_first_address() {
    let got = check("HTTPS://Example.COM/a?b").expect("public");
    assert_eq!(
        (got.host(), got.port(), got.address().to_string()),
        ("example.com", 443, "93.184.216.34:443".to_owned())
    );
    let got = check("http://example.com:8080/").expect("public");
    assert_eq!(got.port(), 8080);
    assert_eq!(
        check("http://example.com:0/")
            .expect("port 0 is no port")
            .port(),
        80
    );
    assert_eq!(
        check("http://example.com:00443/")
            .expect("leading zeros")
            .port(),
        443
    );
    assert_eq!(
        check("http://example.com:/").expect("an empty port").port,
        80
    );
    let got = check("http://[2606:4700:4700::1111]:81/").expect("public IPv6");
    assert_eq!((got.host(), got.port()), ("2606:4700:4700::1111", 81));
}

#[test]
fn a_scheme_other_than_http_or_https_or_a_missing_host_is_refused() {
    for url in [
        "ftp://example.com/",
        "file:///etc/passwd",
        "example.com",
        "//example.com/",
        "http://",
        "http:///x",
        "http://:80/",
        "http://@/",
        "javascript:alert(1)",
        "",
        "http:example.com",
    ] {
        assert_eq!(
            refusal(url),
            "only http and https URLs are fetched",
            "{url}"
        );
    }
}

#[test]
fn credentials_are_refused_in_every_form_of_userinfo() {
    for url in [
        "http://u@example.com/",
        "http://u:p@example.com/",
        "http://:@example.com/",
        "http://a@b@example.com/",
        "http://example.com\\@evil.com/",
        "http://u%40x@example.com/",
    ] {
        assert_eq!(refusal(url), "a URL with credentials is refused", "{url}");
    }
}

#[test]
fn a_bad_port_is_refused() {
    for url in [
        "http://example.com:65536/",
        "http://example.com:-1/",
        "http://example.com:x/",
        "http://example.com:80:80/",
        "http://example.com:+80/",
        "http://[::1]:99999/",
    ] {
        assert_eq!(refusal(url), "bad port", "{url}");
    }
}

#[test]
fn a_host_the_port_does_not_read_exactly_is_refused() {
    for url in [
        "http://exämple.com/",
        "http://example.com\\.evil.com/",
        "http://ex%61mple.com/",
        "http://a b/",
        "http://ex;ample.com/",
        "http://[v1.x]/",
        "http://[::1%a b]/",
        "http://[fe80::1%eth0]/",
        "http://[2606:4700:4700::1111%eth0]/",
        "http://[2606:4700:4700::1111%25eth0]/",
    ] {
        assert!(matches!(check(url), Err(GuardError::Refused(_))), "{url}");
    }
}

#[test]
fn a_non_public_address_anywhere_in_the_answer_is_refused() {
    for url in [
        "http://private.example/",
        "http://v6private.example/",
        "http://mixed.example/",
        "http://127.0.0.1/",
        "http://[::1]/",
        "http://[::ffff:7f00:1]/",
        "http://[fec0::1]/",
        "http://[0:0:0:ffff::1]/",
        "http://169.254.169.254/latest",
    ] {
        let text = refusal(url);
        assert!(
            text.ends_with(" resolves to a non-public address"),
            "{url}: {text}"
        );
    }
    assert_eq!(
        refusal("http://private.example/"),
        "private.example resolves to a non-public address"
    );
}

#[test]
fn a_failed_lookup_and_an_empty_answer_are_failures_with_pythons_text() {
    assert_eq!(
        check("http://fail.example/").expect_err("fails"),
        GuardError::Failed(
            "cannot resolve fail.example: [Errno -2] Name or service not known".to_owned()
        )
    );
    assert_eq!(
        check("http://empty.example/").expect_err("empty"),
        GuardError::Failed("no address for empty.example".to_owned())
    );
}

#[test]
fn an_allowed_host_skips_the_address_check_on_the_first_hop_only() {
    let allowed = vec![
        "private.example".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    for url in [
        "http://private.example/",
        "http://PRIVATE.example/",
        "http://127.0.0.1/",
        "http://[::1]/",
    ] {
        assert!(
            checked_address(url, 0, &allowed, &FakeResolver).is_ok(),
            "{url}"
        );
        assert!(
            checked_address(url, 1, &allowed, &FakeResolver).is_err(),
            "{url} on a redirect"
        );
    }
    assert!(
        checked_address("http://mixed.example/", 0, &allowed, &FakeResolver).is_err(),
        "not in the list"
    );
}

#[test]
fn the_first_address_is_returned_even_when_a_later_one_is_allowed_to_be_private() {
    let allowed = vec!["mixed.example".to_owned()];
    let got =
        checked_address("http://mixed.example/", 0, &allowed, &FakeResolver).expect("allowed");
    assert_eq!(got.address().to_string(), "93.184.216.34:80");
}

#[test]
fn the_request_target_is_what_python_sends() {
    for (url, target) in [
        ("http://example.com", "/"),
        ("http://example.com/a/b", "/a/b"),
        ("http://example.com/a?b=1&c", "/a?b=1&c"),
        ("http://example.com?b", "/?b"),
        ("http://example.com/a?", "/a"),
        ("http://example.com/a?b#frag", "/a?b"),
        ("http://example.com/#frag", "/"),
        ("http://example.com//x", "////x"),
        ("http://example.com/a\tb\n", "/ab"),
    ] {
        assert_eq!(check(url).expect(url).request_target(), target, "{url}");
    }
}

#[test]
fn the_host_header_and_the_tls_name_come_from_the_checked_parts() {
    let got = check("HTTPS://Example.COM:8443/a").expect("public");
    assert_eq!(got.host_header(), "Example.COM:8443");
    assert_eq!(got.server_name(), "example.com");
    assert_eq!(got.scheme(), "https");
    let got = check("http://[2606:4700:4700::1111]:81/").expect("public IPv6");
    assert_eq!(got.host_header(), "[2606:4700:4700::1111]:81");
    assert_eq!(got.server_name(), "2606:4700:4700::1111");
}

#[test]
fn a_byte_http_client_would_refuse_in_the_request_target_is_refused_here() {
    for url in [
        "http://example.com/a b",
        "http://example.com/a/\u{7f}",
        "http://example.com/a\u{1}",
        "http://example.com/a?b c",
        "http://example.com/a?b\u{b}c",
        "http://example.com/é",
        "http://example.com/a?q=é",
        "http://example.com/\u{a0}",
    ] {
        let text = refusal(url);
        assert!(text.starts_with("invalid URL"), "{url}: {text}");
    }
    // the fragment is never sent, so what it holds does not matter
    assert!(check("http://example.com/a#é b").is_ok());
}
