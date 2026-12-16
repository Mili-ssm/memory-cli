use super::{may_be_http, stem, urlparse_may_raise};

#[test]
fn the_stem_drops_the_md_suffix() {
    assert_eq!(
        stem("literature/computing/2017-vaswani-attention.md"),
        "2017-vaswani-attention"
    );
    assert_eq!(stem("literature/a/x.y.MD"), "x.y");
}

#[test]
fn a_url_that_urlparse_could_read_as_http_is_not_called_non_http() {
    for url in [
        "http://a",
        "HTTPS://a",
        " \t http://a",
        "ht\ttp://a",
        "\u{1}http:x",
        "httpfoo",
    ] {
        assert!(may_be_http(url), "{url:?}");
    }
    for url in ["ftp://a", "", "file:///x", "a.example/http", "h"] {
        assert!(!may_be_http(url), "{url:?}");
    }
}

#[test]
fn a_netloc_urlparse_may_refuse_is_flagged() {
    for url in [
        "//[x",
        "ftp://[::1",
        "ftp://h]/",
        "ftp://h\u{2100}/",
        "x\t//[y",
    ] {
        assert!(urlparse_may_raise(url), "{url:?}");
    }
    for url in ["ftp://a", "[a, b]", "mailto:x[1]", "", "a/b"] {
        assert!(!urlparse_may_raise(url), "{url:?}");
    }
}
