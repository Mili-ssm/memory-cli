use std::cell::RefCell;
use std::io::{self, Cursor, Read, Write};
use std::net::SocketAddr;
use std::rc::Rc;

use super::super::connect::{Connector, Stream};
use super::super::resolver::FakeResolver;
use super::*;

/// Per connection: the address, the TLS name and the request bytes written.
type Seen = Rc<RefCell<Vec<(SocketAddr, Option<String>, Vec<u8>)>>>;

/// A connector that answers the n-th connection with the n-th canned reply (the last one repeats), spending `cost`
/// on each connect, and keeps what it saw.
struct Script {
    replies: Vec<Vec<u8>>,
    cost: Duration,
    seen: Seen,
}

struct Pipe {
    reply: Cursor<Vec<u8>>,
    index: usize,
    seen: Seen,
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reply.read(buf)
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.seen.borrow_mut()[self.index].2.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Connector for Script {
    fn connect(
        &self,
        address: SocketAddr,
        tls_name: Option<&str>,
        _: Duration,
        _: Instant,
    ) -> io::Result<Box<dyn Stream>> {
        std::thread::sleep(self.cost);
        let index = self.seen.borrow().len();
        self.seen
            .borrow_mut()
            .push((address, tls_name.map(str::to_owned), Vec::new()));
        let reply = self.replies[index.min(self.replies.len() - 1)].clone();
        Ok(Box::new(Pipe {
            reply: Cursor::new(reply),
            index,
            seen: Rc::clone(&self.seen),
        }))
    }
}

fn script(replies: &[&str]) -> Script {
    Script {
        replies: replies.iter().map(|r| r.as_bytes().to_vec()).collect(),
        cost: Duration::ZERO,
        seen: Rc::default(),
    }
}

fn redirect(status: u16, location: &str) -> String {
    format!("HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n")
}

const PAGE: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: Text/HTML; Charset=UTF-8\r\nContent-Length: 2\r\n\r\nhi";

#[allow(clippy::unnecessary_wraps, reason = "the shape `limit_for` has")]
fn limit(_: &str) -> Result<usize, String> {
    Ok(1024)
}

fn run(url: &str, connector: &Script, options: &Options) -> Result<(Vec<u8>, String), String> {
    fetch_raw(url, &limit, options, &FakeResolver, connector).map_err(|e| e.to_string())
}

/// A resolver that counts its calls.
struct Counting(std::cell::Cell<usize>);

impl Resolver for Counting {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        self.0.set(self.0.get() + 1);
        FakeResolver.resolve(host, port)
    }
}

fn go(url: &str, replies: &[&str]) -> Result<(Vec<u8>, String), String> {
    run(url, &script(replies), &Options::default())
}

fn urls(connector: &Script) -> Vec<String> {
    connector
        .seen
        .borrow()
        .iter()
        .map(|(address, _, request)| {
            let text = String::from_utf8_lossy(request).into_owned();
            let target = text.split(' ').nth(1).unwrap_or_default().to_owned();
            let host = text
                .lines()
                .find_map(|l| l.strip_prefix("Host: "))
                .unwrap_or_default()
                .to_owned();
            format!("{address} {host}{target}")
        })
        .collect()
}

#[test]
fn a_200_gives_the_body_and_the_content_type_lowercased_with_its_parameters() {
    assert_eq!(
        go("http://example.com/", &[PAGE]),
        Ok((b"hi".to_vec(), "text/html; charset=utf-8".to_owned()))
    );
}

#[test]
fn the_sandbox_refuses_before_any_lookup_or_connection() {
    let connector = script(&[PAGE]);
    let options = Options {
        sandboxed: true,
        ..Options::default()
    };
    assert_eq!(
        run("not even a url", &connector, &options),
        Err("network access is off in this session".to_owned())
    );
    assert!(connector.seen.borrow().is_empty());
}

#[test]
fn every_redirect_status_is_followed_to_the_joined_url() {
    for status in [301, 302, 303, 307, 308] {
        let connector = script(&[&redirect(status, "/b?x=1#frag"), PAGE]);
        let got = run("http://example.com/a/", &connector, &Options::default());
        assert!(got.is_ok(), "{status}: {got:?}");
        assert_eq!(
            urls(&connector),
            [
                "93.184.216.34:80 example.com/a/",
                "93.184.216.34:80 example.com/b?x=1"
            ],
            "{status}"
        );
    }
}

#[test]
fn a_redirect_may_leave_https_for_http_as_python_does() {
    let connector = script(&[&redirect(302, "http://other.example/x"), PAGE]);
    assert!(run("https://example.com/", &connector, &Options::default()).is_ok());
    let seen = connector.seen.borrow();
    assert_eq!(seen[0].1.as_deref(), Some("example.com"));
    assert_eq!(seen[1].1, None);
}

#[test]
fn a_chain_of_max_redirects_ends_and_one_more_is_too_many() {
    let hop = redirect(302, "/next");
    for (max, replies, want) in [
        (2, vec![&hop[..], &hop, PAGE], Ok(())),
        (
            2,
            vec![&hop[..], &hop, &hop, PAGE],
            Err("too many redirects"),
        ),
        (0, vec![&hop[..], PAGE], Err("too many redirects")),
        (0, vec![PAGE], Ok(())),
    ] {
        let connector = script(&replies);
        let options = Options {
            max_redirects: max,
            ..Options::default()
        };
        let got = run("http://example.com/", &connector, &options);
        assert_eq!(got.map(|_| ()), want.map_err(str::to_owned), "max {max}");
        assert!(connector.seen.borrow().len() <= max + 1, "max {max}");
    }
}

#[test]
fn a_status_other_than_200_and_the_redirects_fails_with_it() {
    for status in [204, 300, 304, 305, 404, 500] {
        let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(
            go("http://example.com/", &[&reply]),
            Err(format!("HTTP {status}"))
        );
    }
}

#[test]
fn a_location_that_cannot_be_followed_ends_the_fetch() {
    let bare = "HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n";
    let empty = "HTTP/1.1 302 Found\r\nLocation:\r\nContent-Length: 0\r\n\r\n";
    let twice = "HTTP/1.1 302 Found\r\nLocation: /a\r\nLocation: /b\r\nContent-Length: 0\r\n\r\n";
    let accent = b"HTTP/1.1 302 Found\r\nLocation: /caf\xe9\r\nContent-Length: 0\r\n\r\n";
    for (reply, want) in [
        (bare, "redirect without a location (302)"),
        (empty, "redirect without a location (302)"),
        (twice, "redirect with more than one location"),
    ] {
        assert_eq!(go("http://example.com/", &[reply]), Err(want.to_owned()));
    }
    let connector = Script {
        replies: vec![accent.to_vec()],
        cost: Duration::ZERO,
        seen: Rc::default(),
    };
    assert_eq!(
        run("http://example.com/", &connector, &Options::default()),
        Err("redirect location is not ASCII".to_owned())
    );
}

#[test]
fn a_redirect_target_goes_through_the_guard() {
    for (location, want) in [
        ("ftp://example.com/", "only http and https URLs are fetched"),
        (
            "http://u:p@example.com/",
            "a URL with credentials is refused",
        ),
        (
            "http://private.example/",
            "private.example resolves to a non-public address",
        ),
        (
            "http://10.0.0.1/",
            "10.0.0.1 resolves to a non-public address",
        ),
        ("http://[::1]/", "::1 resolves to a non-public address"),
    ] {
        assert_eq!(
            go("http://example.com/", &[&redirect(302, location), PAGE]),
            Err(want.to_owned()),
            "{location}"
        );
    }
}

/// `allow_hosts` skips the address check for the URL given and for nothing a redirect names, even the same host.
#[test]
fn allow_hosts_counts_on_the_first_hop_only() {
    let allowed = ["Private.Local".to_owned()];
    let options = Options {
        allow_hosts: &allowed,
        ..Options::default()
    };
    let connector = script(&[PAGE]);
    assert!(run("http://private.local/", &connector, &options).is_ok());
    assert_eq!(urls(&connector), ["10.0.0.1:80 private.local/"]);
    for target in [
        "http://private.local/again",
        "/again",
        "http://private.other/",
    ] {
        let connector = script(&[&redirect(302, target), PAGE]);
        let got = run("http://private.local/", &connector, &options);
        assert!(
            got.as_ref()
                .is_err_and(|e| e.ends_with("resolves to a non-public address")),
            "{target}: {got:?}"
        );
        assert_eq!(connector.seen.borrow().len(), 1, "{target}");
    }
}

#[test]
fn a_failed_lookup_or_a_closed_connection_fails_the_fetch() {
    assert_eq!(
        go("http://fail.example/", &[PAGE]),
        Err("cannot resolve fail.example: [Errno -2] Name or service not known".to_owned())
    );
    assert_eq!(
        go("http://empty.example/", &[PAGE]),
        Err("no address for empty.example".to_owned())
    );
    assert!(go("http://example.com/", &[""]).is_err());
}

#[test]
fn the_body_limit_truncates_or_fails_and_the_type_can_be_refused() {
    let big = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 10\r\n\r\n0123456789";
    let small = |_: &str| Ok(4);
    let fetch = |over, limit_for: &dyn Fn(&str) -> Result<usize, String>| {
        let options = Options {
            over,
            ..Options::default()
        };
        fetch_raw(
            "http://example.com/",
            limit_for,
            &options,
            &FakeResolver,
            &script(&[big]),
        )
    };
    assert_eq!(
        fetch(Over::Truncate, &small),
        Ok((b"0123".to_vec(), "text/plain".to_owned()))
    );
    assert!(matches!(
        fetch(Over::Fail, &small),
        Err(FetchError::Failed(_))
    ));
    let no = |kind: &str| Err(format!("not checked: {kind}"));
    assert_eq!(
        fetch(Over::Fail, &no),
        Err(FetchError::Limit("not checked: text/plain".to_owned()))
    );
}

#[test]
fn the_total_deadline_spans_the_hops() {
    let connector = Script {
        cost: Duration::from_millis(60),
        ..script(&[&redirect(302, "/b"), &redirect(302, "/c"), PAGE])
    };
    let options = Options {
        deadline: Duration::from_millis(100),
        ..Options::default()
    };
    assert_eq!(
        run("http://example.com/", &connector, &options),
        Err("total time limit passed".to_owned())
    );
    assert!(connector.seen.borrow().len() <= 2);
    let options = Options {
        deadline: Duration::ZERO,
        ..Options::default()
    };
    let connector = script(&[PAGE]);
    let resolver = Counting(std::cell::Cell::new(0));
    assert_eq!(
        fetch_raw(
            "http://example.com/",
            &limit,
            &options,
            &resolver,
            &connector
        )
        .map_err(|e| e.to_string()),
        Err("total time limit passed".to_owned())
    );
    assert!(connector.seen.borrow().is_empty());
    assert_eq!(
        resolver.0.get(),
        0,
        "the deadline is checked before resolving"
    );
}

const WEB_PORTS: &[u16] = &[80, 443];

fn web_only() -> Options<'static> {
    Options {
        ports: Some(WEB_PORTS),
        ..Options::default()
    }
}

#[test]
fn a_redirect_to_another_port_of_a_public_host_is_refused_when_ports_are_limited() {
    // the host is public and the guard lets it pass: only the port tells this is not a web page
    let connector = script(&[&redirect(302, "http://example.com:6379/"), PAGE]);
    let got = run("http://example.com/", &connector, &web_only());
    assert_eq!(got, Err("port not allowed".to_owned()));
    assert_eq!(connector.seen.borrow().len(), 1, "no connection to :6379");
    // the same redirect, and any port at all, is what `fetch-sources` follows today
    let connector = script(&[&redirect(302, "http://example.com:6379/"), PAGE]);
    assert!(run("http://example.com/", &connector, &Options::default()).is_ok());
    assert_eq!(connector.seen.borrow().len(), 2);
}

#[test]
fn a_named_host_is_fetched_on_any_port_on_the_first_hop_only() {
    let named = vec!["Example.com".to_owned()];
    let options = Options {
        allow_hosts: &named,
        ports: Some(WEB_PORTS),
        ..Options::default()
    };
    let connector = script(&[PAGE]);
    assert!(run("http://example.com:8080/", &connector, &options).is_ok());
    assert_eq!(connector.seen.borrow()[0].0.port(), 8080);
    // a host that is not named keeps 80 and 443, and so does every later hop, the named host included
    let connector = script(&[PAGE]);
    assert_eq!(
        run("http://other.example:8080/", &connector, &options),
        Err("port not allowed".to_owned())
    );
    let connector = script(&[&redirect(302, "http://example.com:6379/"), PAGE]);
    assert_eq!(
        run("http://example.com:8080/", &connector, &options),
        Err("port not allowed".to_owned())
    );
    assert_eq!(connector.seen.borrow().len(), 1, "no connection to :6379");
}

#[test]
fn the_first_hop_and_the_default_ports_follow_the_same_rule() {
    let connector = script(&[PAGE]);
    assert_eq!(
        run("http://example.com:8080/", &connector, &web_only()),
        Err("port not allowed".to_owned())
    );
    assert!(connector.seen.borrow().is_empty());
    for url in [
        "http://example.com/",
        "http://example.com:80/",
        "https://example.com:443/",
        "http://example.com:0/",
    ] {
        assert!(run(url, &script(&[PAGE]), &web_only()).is_ok(), "{url}");
    }
}

#[test]
fn a_tab_or_a_newline_inside_the_url_does_not_hide_the_port() {
    // `urllib.parse` drops them before it reads the port: 63<tab>79 is 6379
    for hidden in ["63\t79", "6\n379", "\t6379", "6379\r"] {
        let first = format!("http://example.com:{hidden}/");
        let connector = script(&[PAGE]);
        let got = run(&first, &connector, &web_only());
        assert_eq!(got, Err("port not allowed".to_owned()), "{first:?}");
        assert!(connector.seen.borrow().is_empty(), "{first:?}");
        // and as a `Location`: a redirect is joined to the URL before the guard reads it (a line break cannot sit in
        // a header line, so only the tab is tried there)
        if hidden.contains(['\n', '\r']) {
            continue;
        }
        let connector = script(&[
            &redirect(302, &format!("http://example.com:{hidden}/")),
            PAGE,
        ]);
        let got = run("http://example.com/", &connector, &web_only());
        assert_eq!(got, Err("port not allowed".to_owned()), "{hidden:?}");
        assert_eq!(connector.seen.borrow().len(), 1, "{hidden:?}");
    }
}
