use super::*;

fn split_ok(url: &str) -> Split {
    split(url, "").expect("a URL that splits")
}

fn parts(url: &str) -> [String; 5] {
    let s = split_ok(url);
    [s.scheme, s.netloc, s.path, s.query, s.fragment]
}

#[test]
fn a_url_splits_into_its_five_parts() {
    assert_eq!(
        parts("HTTP://Host:80/a/b?q=1#f"),
        ["http", "Host:80", "/a/b", "q=1", "f"]
    );
    assert_eq!(parts("https://h"), ["https", "h", "", "", ""]);
    assert_eq!(parts("//h/p"), ["", "h", "/p", "", ""]);
    assert_eq!(parts("http:/p"), ["http", "", "/p", "", ""]);
    assert_eq!(parts("http:h/p"), ["http", "", "h/p", "", ""]);
    assert_eq!(parts("http://h?q#f?g"), ["http", "h", "", "q", "f?g"]);
    assert_eq!(
        parts("1http://h"),
        ["", "", "1http://h", "", ""],
        "a scheme starts with a letter"
    );
    assert_eq!(parts("h ttp://h"), ["", "", "h ttp://h", "", ""]);
}

#[test]
fn leading_controls_and_inner_tabs_and_newlines_go_as_urlsplit_drops_them() {
    assert_eq!(parts("\x00 \x1f http://h/p"), ["http", "h", "/p", "", ""]);
    assert_eq!(parts(" \x1f\x01http://h/p"), ["http", "h", "/p", "", ""]);
    assert_eq!(parts("ht\ttp://h\n/\rp"), ["http", "h", "/p", "", ""]);
    assert_eq!(
        parts("http://h/p \x0b")[2],
        "/p \x0b",
        "only the start is stripped"
    );
}

#[test]
fn the_host_is_what_follows_the_last_at_and_lowercased() {
    let split = split_ok("http://U:P@Ex.COM:8080/");
    let info = split.host_info();
    assert_eq!(
        (info.hostname.as_str(), info.port, info.userinfo),
        ("ex.com", Some("8080"), true)
    );
    let split = split_ok("http://a@b@host/");
    assert_eq!(split.host_info().hostname, "host");
    let split = split_ok("http://[FE80::1%EtH0]:81/");
    let info = split.host_info();
    assert_eq!(
        (info.hostname.as_str(), info.bracketed, info.port),
        ("fe80::1%EtH0", true, Some("81"))
    );
    assert_eq!(split_ok("http://h:/").host_info().port, None);
    assert_eq!(split_ok("http://:80/").host_info().hostname, "");
    assert_eq!(split_ok("http://a:80:90/").host_info().port, Some("80:90"));
}

#[test]
fn a_port_is_ascii_digits_up_to_65535() {
    for (text, want) in [
        ("80", Some(80)),
        ("0", Some(0)),
        ("00080", Some(80)),
        ("65535", Some(65535)),
        ("65536", None),
        ("99999999999999999999", None),
        ("-1", None),
        ("+80", None),
        ("8 0", None),
        ("0x50", None),
        ("٨٠", None),
        ("１２", None),
        ("", None),
        ("80:90", None),
    ] {
        assert_eq!(parse_port(text), want, "{text:?}");
    }
}

#[test]
fn what_urlsplit_raises_on_is_an_error_here() {
    for url in [
        "http://[::1/",
        "http://::1]/",
        "http://[::1]]/",
        "http://[[::1]]/",
        "http://[127.0.0.1]/",
        "http://[]/",
        "http://[x]/",
        "http://[::1]x/",
        "http://x[::1]/",
        "http://u[x]@h/",
        "http://[v.x]/",
        "http://[::1%]/",
        "http://[::1%a%b]/",
        "http://[1:2:3]/",
    ] {
        assert!(split(url, "").is_err(), "{url}");
    }
    for url in [
        "http://[::1]/",
        "http://[::1]:80/",
        "http://[fe80::1%eth0]/",
        "http://[v1.x]/",
        "http://u@[::1]/",
    ] {
        assert!(split(url, "").is_ok(), "{url}");
    }
}

#[test]
fn a_non_ascii_authority_is_refused_but_a_non_ascii_path_is_not() {
    assert_eq!(
        split("http://exämple.com/", ""),
        Err(UrlError::NonAsciiAuthority)
    );
    assert_eq!(
        split("http://h/é?é#é", "").map(|s| s.path),
        Ok("/é".to_owned())
    );
}

/// `(base, relative, urljoin under CPython 3.12)`.
const JOINS: &[(&str, &str, &str)] = &[
    ("http://a/b/c/d;p?q", "g", "http://a/b/c/g"),
    ("http://a/b/c/d;p?q", "./g", "http://a/b/c/g"),
    ("http://a/b/c/d;p?q", "g/", "http://a/b/c/g/"),
    ("http://a/b/c/d;p?q", "/g", "http://a/g"),
    ("http://a/b/c/d;p?q", "//g", "http://g"),
    ("http://a/b/c/d;p?q", "?y", "http://a/b/c/d;p?y"),
    ("http://a/b/c/d;p?q", "g?y", "http://a/b/c/g?y"),
    ("http://a/b/c/d;p?q", "#s", "http://a/b/c/d;p?q#s"),
    ("http://a/b/c/d;p?q", "g#s", "http://a/b/c/g#s"),
    ("http://a/b/c/d;p?q", ";x", "http://a/b/c/;x"),
    ("http://a/b/c/d;p?q", "g;x?y#s", "http://a/b/c/g;x?y#s"),
    ("http://a/b/c/d;p?q", ".", "http://a/b/c/"),
    ("http://a/b/c/d;p?q", "..", "http://a/b/"),
    ("http://a/b/c/d;p?q", "../..", "http://a/"),
    ("http://a/b/c/d;p?q", "../../../g", "http://a/g"),
    ("http://a/b/c/d;p?q", "g/../h", "http://a/b/c/h"),
    ("http://a/b/c/d;p?q", "http://x/y", "http://x/y"),
    ("http://a/b/c/d;p?q", "ftp://x/y", "ftp://x/y"),
    ("http://a/b/c/d;p?q", "javascript:x", "javascript:x"),
    ("http://a/b", "", "http://a/b"),
    ("", "http://x/", "http://x/"),
    ("http://a", "b", "http://a/b"),
    ("http://a/x?q=1#f", "?", "http://a/x?q=1"), // 3.15 gives `http://a/x?`
    ("http://a/x", "//[::1]:8/p", "http://[::1]:8/p"),
];

#[test]
fn urljoin_resolves_as_python_3_12() {
    for (base, rel, want) in JOINS {
        assert_eq!(
            join(base, rel).as_deref(),
            Ok(*want),
            "join({base:?}, {rel:?})"
        );
    }
}

#[test]
fn a_join_with_an_unsplittable_url_is_an_error() {
    assert!(join("http://a/", "//[::1/").is_err());
    assert!(join("http://[x/", "p").is_err());
    assert!(join("http://a/", "//é.com/").is_err());
}
