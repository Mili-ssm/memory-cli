use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::super::connect::{Connector, Stream};
use super::super::guard::{Checked, checked_address};
use super::super::resolver::FakeResolver;
use super::*;

/// What the fake connector saw.
#[derive(Default)]
struct Seen {
    connects: Vec<(SocketAddr, Option<String>, Duration)>,
    written: Vec<u8>,
    deadlines: Vec<Instant>,
}

/// A server that answers with `reply`, handing out at most `step` bytes per read, then ends with `end`: a clean EOF,
/// or an error kind (a stalled peer is `TimedOut`).
struct Fake {
    reply: Vec<u8>,
    step: usize,
    end: Option<io::ErrorKind>,
    seen: Rc<RefCell<Seen>>,
    connect_error: Option<io::ErrorKind>,
}

struct FakeStream {
    reply: io::Cursor<Vec<u8>>,
    step: usize,
    end: Option<io::ErrorKind>,
    seen: Rc<RefCell<Seen>>,
}

impl Read for FakeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = buf.len().min(self.step);
        let count = self.reply.read(&mut buf[..room])?;
        match self.end {
            Some(kind) if count == 0 => Err(kind.into()),
            _ => Ok(count),
        }
    }
}

impl Write for FakeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.seen.borrow_mut().written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Connector for Fake {
    fn connect(
        &self,
        address: SocketAddr,
        tls_name: Option<&str>,
        timeout: Duration,
        deadline: Instant,
    ) -> io::Result<Box<dyn Stream>> {
        self.seen.borrow_mut().deadlines.push(deadline);
        self.seen
            .borrow_mut()
            .connects
            .push((address, tls_name.map(str::to_owned), timeout));
        if let Some(kind) = self.connect_error {
            return Err(kind.into());
        }
        Ok(Box::new(FakeStream {
            reply: io::Cursor::new(self.reply.clone()),
            step: self.step,
            end: self.end,
            seen: Rc::clone(&self.seen),
        }))
    }
}

fn fake(reply: &[u8]) -> Fake {
    Fake {
        reply: reply.to_vec(),
        step: usize::MAX,
        end: None,
        seen: Rc::default(),
        connect_error: None,
    }
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn target(url: &str) -> Checked {
    checked_address(url, 0, &[], &FakeResolver).expect(url)
}

const OK: &str = "HTTP/1.1 200 OK\r\n";

fn run(reply: &[u8], limit: usize, over: Over) -> Result<Response, HttpError> {
    let limit_for = move |_: &str| Ok(limit);
    run_with(&fake(reply), "http://example.com/", &limit_for, over)
}

fn run_with(
    connector: &Fake,
    url: &str,
    limit_for: &dyn Fn(&str) -> Result<usize, String>,
    over: Over,
) -> Result<Response, HttpError> {
    let opts = Options {
        accept: DEFAULT_ACCEPT,
        user_agent: DEFAULT_USER_AGENT,
        timeout: Duration::from_secs(30),
        over,
        limit_for,
    };
    get(connector, &target(url), &opts, far())
}

fn body_of(reply: &str, limit: usize, over: Over) -> Result<Vec<u8>, String> {
    run(reply.as_bytes(), limit, over)
        .map(|r| r.body)
        .map_err(|e| e.to_string())
}

// ---- the request

/// Python 3.15's `http.client` bytes for the same URLs (headers `Accept`, `User-Agent`, `Host`, `Accept-Encoding`,
/// built as `_exchange` does), plus our `Connection: close`.
#[test]
fn the_request_bytes_are_what_python_sends_plus_connection_close() {
    let python = |line: &str, host: &str| {
        format!(
            "GET {line} HTTP/1.1\r\nAccept: text/html,text/plain,application/pdf\r\nUser-Agent: mem-research\r\nHost: {host}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
        )
    };
    let rows = [
        (
            "https://Example.COM:8443/a/b?x=1#frag",
            python("/a/b?x=1", "Example.COM:8443"),
        ),
        ("http://example.com", python("/", "example.com")),
        ("http://example.com?q=1", python("/?q=1", "example.com")),
        ("http://example.com//x", python("////x", "example.com")),
        (
            "http://[2606:4700:4700::1111]:81/",
            python("/", "[2606:4700:4700::1111]:81"),
        ),
        ("http://example.com/a?", python("/a", "example.com")),
    ];
    for (url, expected) in rows {
        let connector = fake(b"HTTP/1.1 204 No Content\r\n\r\n");
        run_with(&connector, url, &|_| Ok(10), Over::Fail).expect(url);
        let seen = connector.seen.borrow();
        assert_eq!(String::from_utf8_lossy(&seen.written), expected, "{url}");
    }
}

#[test]
fn the_connection_goes_to_the_checked_address_with_the_tls_name_only_for_https() {
    for (url, name) in [
        ("http://example.com:8080/", None),
        ("https://Example.com/", Some("example.com")),
    ] {
        let connector = fake(b"HTTP/1.1 404 Not Found\r\n\r\n");
        let checked = target(url);
        let limit_for = |_: &str| Ok(1);
        let opts = Options {
            accept: DEFAULT_ACCEPT,
            user_agent: DEFAULT_USER_AGENT,
            timeout: Duration::from_secs(7),
            over: Over::Fail,
            limit_for: &limit_for,
        };
        let deadline = far();
        get(&connector, &checked, &opts, deadline).expect("a 404 is a response");
        assert_eq!(connector.seen.borrow().deadlines, vec![deadline]);
        let seen = connector.seen.borrow();
        assert_eq!(
            seen.connects,
            vec![(
                checked.address(),
                name.map(str::to_owned),
                Duration::from_secs(7)
            )],
            "{url}"
        );
    }
}

#[test]
fn a_header_with_a_line_break_is_refused_before_connecting() {
    let connector = fake(b"");
    let limit_for = |_: &str| Ok(1);
    let opts = Options {
        accept: "*/*\r\nX-Evil: 1",
        user_agent: DEFAULT_USER_AGENT,
        timeout: Duration::from_secs(1),
        over: Over::Fail,
        limit_for: &limit_for,
    };
    assert!(get(&connector, &target("http://example.com/"), &opts, far()).is_err());
    assert_eq!(connector.seen.borrow().connects.len(), 0);
}

#[test]
fn a_connect_failure_and_a_timeout_have_their_own_texts() {
    let mut connector = fake(b"");
    connector.connect_error = Some(io::ErrorKind::ConnectionRefused);
    let error =
        run_with(&connector, "http://example.com/", &|_| Ok(1), Over::Fail).expect_err("refused");
    assert!(
        error.to_string().to_lowercase().contains("refused"),
        "{error}"
    );
    let mut connector = fake(b"");
    connector.connect_error = Some(io::ErrorKind::TimedOut);
    let error =
        run_with(&connector, "http://example.com/", &|_| Ok(1), Over::Fail).expect_err("timed out");
    assert_eq!(error.to_string(), "timed out");
}

#[test]
fn the_proxy_variables_are_not_in_the_net_code() {
    let names = ["HTTP", "HTTPS", "ALL", "NO"].map(|p| format!("{p}_PROXY"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("platform/resolver.rs")];
    let mut folders = vec![root.join("net")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("a folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    for path in files {
        // this file names them (to look for them)
        if path.ends_with("http/tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .expect("a source file")
            .to_uppercase();
        for name in &names {
            assert!(!text.contains(name), "{} names {name}", path.display());
        }
    }
}

// ---- the status line and the headers

#[test]
fn a_redirect_returns_its_headers_untouched_and_no_body() {
    let reply = "HTTP/1.1 302 Found\r\nLocation:  /a b\x01\tc \r\nlocation: x\r\nSet-Cookie: a=b\r\nContent-Length: 5\r\n\r\nhello";
    let response = run(reply.as_bytes(), 100, Over::Fail).expect("a response");
    assert_eq!(response.status, 302);
    assert_eq!(response.body, b"");
    // duplicates joined as `getheader` does; the value is not cleaned
    assert_eq!(
        response.header("LOCATION").as_deref(),
        Some("/a b\x01\tc, x")
    );
    assert_eq!(response.header("set-cookie").as_deref(), Some("a=b"));
    assert_eq!(response.header("missing"), None);
}

#[test]
fn a_location_byte_above_ascii_is_a_latin1_character_for_the_next_step_to_refuse() {
    let reply = b"HTTP/1.1 301 Moved\r\nLocation: /\xe9\r\n\r\n";
    let response = run(reply, 100, Over::Fail).expect("a response");
    assert_eq!(response.header("location").as_deref(), Some("/\u{e9}"));
}

#[test]
fn status_lines_that_are_not_http_1_are_refused() {
    for line in [
        "",
        "HTTP/2 200 OK",
        "HTTP/1.2 200 OK",
        "HTTP/1.1200 OK",
        "HTTP/1.1 20 OK",
        "HTTP/1.1 2000 OK",
        "HTTP/1.1 +20 OK",
        "HTTP/1.1 099 Low",
        "HTTP/1.1 200OK",
        "ICY 200 OK",
        "http/1.1 200 OK",
    ] {
        let reply = format!("{line}\r\n\r\n");
        assert!(run(reply.as_bytes(), 10, Over::Fail).is_err(), "{line:?}");
    }
}

#[test]
fn a_status_line_without_a_reason_and_http_1_0_are_accepted() {
    for line in ["HTTP/1.1 200", "HTTP/1.0 200 OK", "HTTP/1.1 200 "] {
        let reply = format!("{line}\r\nContent-Length: 2\r\n\r\nhi");
        assert_eq!(
            body_of(&reply, 10, Over::Fail),
            Ok(b"hi".to_vec()),
            "{line:?}"
        );
    }
}

#[test]
fn a_100_continue_is_skipped_and_a_hundred_of_them_are_refused() {
    let reply = format!("HTTP/1.1 100 Continue\r\nX: y\r\n\r\n{OK}Content-Length: 1\r\n\r\nz");
    assert_eq!(body_of(&reply, 10, Over::Fail), Ok(b"z".to_vec()));
    let reply = "HTTP/1.1 100 Continue\r\n\r\n".repeat(20);
    assert!(run(reply.as_bytes(), 10, Over::Fail).is_err());
}

#[test]
fn malformed_headers_are_refused() {
    for header in [
        "NoColon",
        "Bad Name: x",
        "Name : x",
        ": empty",
        " folded: x",
        "\tfolded: x",
        "Bad\x00Name: x",
    ] {
        let reply = format!("{OK}{header}\r\n\r\n");
        assert!(run(reply.as_bytes(), 10, Over::Fail).is_err(), "{header:?}");
    }
}

#[test]
fn more_than_100_headers_or_a_line_past_64k_are_refused() {
    let many = format!("{OK}{}\r\n", "X: y\r\n".repeat(101));
    assert!(run(many.as_bytes(), 10, Over::Fail).is_err());
    let hundred = format!("{OK}{}\r\n", "X: y\r\n".repeat(100));
    assert!(run(hundred.as_bytes(), 10, Over::Fail).is_ok());
    let long = format!("{OK}X: {}\r\n\r\n", "a".repeat(65536));
    assert!(run(long.as_bytes(), 10, Over::Fail).is_err());
}

#[test]
fn a_response_that_ends_in_the_headers_or_never_starts_is_an_error() {
    assert!(run(b"", 10, Over::Fail).is_err());
    assert!(run(b"HTTP/1.1 200 OK\r\nA: b\r\n", 10, Over::Fail).is_err());
    assert!(run(b"HTTP/1.1 200 OK", 10, Over::Fail).is_err());
}

#[test]
fn lines_ending_in_a_bare_line_feed_are_read_as_http_client_reads_them() {
    assert_eq!(
        body_of("HTTP/1.1 200 OK\nContent-Length: 2\n\nhi", 10, Over::Fail),
        Ok(b"hi".to_vec())
    );
}

// ---- the body

#[test]
fn only_a_200_has_its_body_read() {
    for status in [201, 204, 301, 404, 500] {
        let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: 5\r\n\r\nhello");
        let limit_for = |_: &str| Err("must not be asked".to_owned());
        let response = run_with(
            &fake(reply.as_bytes()),
            "http://example.com/",
            &limit_for,
            Over::Fail,
        )
        .expect("a response");
        assert_eq!(
            (response.status, response.body.as_slice()),
            (status, b"".as_slice())
        );
    }
}

#[test]
fn the_limit_is_asked_for_the_content_type_without_parameters_in_lowercase() {
    let asked = RefCell::new(Vec::new());
    let limit_for = |ctype: &str| {
        asked.borrow_mut().push(ctype.to_owned());
        Ok(10)
    };
    for header in [
        "Content-Type: Text/HTML; Charset=UTF-8",
        "Content-Type:  application/pdf ",
        "X: y",
    ] {
        let reply = format!("{OK}{header}\r\nContent-Length: 0\r\n\r\n");
        run_with(
            &fake(reply.as_bytes()),
            "http://example.com/",
            &limit_for,
            Over::Fail,
        )
        .expect("ok");
    }
    assert_eq!(*asked.borrow(), ["text/html", "application/pdf", ""]);
}

#[test]
fn a_limit_that_refuses_the_type_ends_the_request_with_its_text() {
    let limit_for = |_: &str| Err("not checked: image/png".to_owned());
    let reply = format!("{OK}Content-Type: image/png\r\nContent-Length: 1\r\n\r\nx");
    let error = run_with(
        &fake(reply.as_bytes()),
        "http://example.com/",
        &limit_for,
        Over::Fail,
    )
    .expect_err("refused");
    assert_eq!(error.to_string(), "not checked: image/png");
}

#[test]
fn content_length_bodies_are_read_whole_in_small_reads_too() {
    let reply = format!("{OK}Content-Length: 11\r\n\r\nhello world");
    let mut connector = fake(reply.as_bytes());
    connector.step = 3;
    let response =
        run_with(&connector, "http://example.com/", &|_| Ok(100), Over::Fail).expect("ok");
    assert_eq!(response.body, b"hello world");
}

#[test]
fn a_content_length_body_that_ends_early_is_an_error_not_a_short_body() {
    let reply = format!("{OK}Content-Length: 10\r\n\r\nhello");
    assert!(body_of(&reply, 100, Over::Fail).is_err());
    assert!(body_of(&reply, 100, Over::Truncate).is_err());
}

#[test]
fn bytes_after_the_content_length_are_not_part_of_the_body() {
    let reply = format!("{OK}Content-Length: 2\r\n\r\nhiEXTRA");
    assert_eq!(body_of(&reply, 100, Over::Fail), Ok(b"hi".to_vec()));
}

#[test]
fn content_length_headers_must_be_one_number_of_digits() {
    for headers in [
        "Content-Length: +5",
        "Content-Length: -5",
        "Content-Length: 5, 5",
        "Content-Length: 0x5",
        "Content-Length: 5 5",
        "Content-Length:",
        "Content-Length: 5\r\nContent-Length: 6",
    ] {
        let reply = format!("{OK}{headers}\r\n\r\nhello");
        assert!(
            run(reply.as_bytes(), 100, Over::Fail).is_err(),
            "{headers:?}"
        );
    }
    let same = format!("{OK}Content-Length: 5\r\ncontent-length: 5\r\n\r\nhello");
    assert_eq!(body_of(&same, 100, Over::Fail), Ok(b"hello".to_vec()));
}

#[test]
fn a_content_length_past_every_number_is_read_only_up_to_the_cap() {
    let reply = format!("{OK}Content-Length: 99999999999999999999999\r\n\r\nabcdef");
    assert_eq!(body_of(&reply, 4, Over::Truncate), Ok(b"abcd".to_vec()));
    assert!(body_of(&reply, 4, Over::Fail).is_err());
}

#[test]
fn a_body_to_the_end_of_the_connection_is_read_when_nothing_frames_it() {
    let reply = format!("{OK}Connection: close\r\n\r\nuntil the end");
    assert_eq!(
        body_of(&reply, 100, Over::Fail),
        Ok(b"until the end".to_vec())
    );
}

#[test]
fn a_slow_or_stalled_server_is_a_timeout_not_a_hang() {
    let reply = format!("{OK}Content-Length: 10\r\n\r\nhal");
    let mut connector = fake(reply.as_bytes());
    connector.end = Some(io::ErrorKind::TimedOut);
    let error = run_with(&connector, "http://example.com/", &|_| Ok(100), Over::Fail)
        .expect_err("timed out");
    assert_eq!(error.to_string(), "timed out");
    let mut connector = fake(b"HTTP/1.1 200 OK\r\n");
    connector.end = Some(io::ErrorKind::WouldBlock);
    let error = run_with(&connector, "http://example.com/", &|_| Ok(100), Over::Fail)
        .expect_err("timed out");
    assert_eq!(error.to_string(), "timed out");
}

#[test]
fn a_connection_reset_mid_body_is_an_error() {
    let reply = format!("{OK}\r\npartial");
    let mut connector = fake(reply.as_bytes());
    connector.end = Some(io::ErrorKind::ConnectionReset);
    assert!(run_with(&connector, "http://example.com/", &|_| Ok(100), Over::Fail).is_err());
}

// ---- the limit

#[test]
fn a_body_of_exactly_the_limit_is_whole_and_one_byte_more_fails_or_is_cut() {
    let reply = format!("{OK}Content-Length: 5\r\n\r\nhello");
    assert_eq!(body_of(&reply, 5, Over::Fail), Ok(b"hello".to_vec()));
    assert_eq!(body_of(&reply, 5, Over::Truncate), Ok(b"hello".to_vec()));
    assert_eq!(body_of(&reply, 4, Over::Truncate), Ok(b"hell".to_vec()));
    let error = body_of(&reply, 4, Over::Fail).expect_err("over");
    assert_eq!(error, "response larger than 0 MB");
}

#[test]
fn the_limit_text_counts_whole_megabytes_as_python_does() {
    let reply = format!("{OK}\r\n{}", "x".repeat(2 * 1024 * 1024 + 1));
    assert_eq!(
        body_of(&reply, 2 * 1024 * 1024, Over::Fail),
        Err("response larger than 2 MB".to_owned())
    );
}

#[test]
fn a_truncated_read_to_close_body_stops_at_the_limit() {
    let reply = format!("{OK}\r\n{}", "x".repeat(1000));
    assert_eq!(body_of(&reply, 10, Over::Truncate).map(|b| b.len()), Ok(10));
}

// ---- chunked

fn chunked(body: &str) -> String {
    format!("{OK}Transfer-Encoding: chunked\r\n\r\n{body}")
}

#[test]
fn chunks_are_joined_and_extensions_and_trailers_are_ignored() {
    let reply = chunked("5;ext=1\r\nhello\r\nA\r\n, world!!!\r\n0\r\nTrailer: x\r\n\r\n");
    assert_eq!(
        body_of(&reply, 100, Over::Fail),
        Ok(b"hello, world!!!".to_vec())
    );
    let reply = chunked("0\r\n\r\n");
    assert_eq!(body_of(&reply, 100, Over::Fail), Ok(Vec::new()));
}

#[test]
fn chunk_sizes_are_hexadecimal_digits_only() {
    for size in [
        "",
        "g",
        "-1",
        "+1",
        "0x5",
        "5 5",
        "fffffffffffffffff",
        " ",
        ";x",
    ] {
        let reply = chunked(&format!("{size}\r\nhello\r\n0\r\n\r\n"));
        assert!(run(reply.as_bytes(), 100, Over::Fail).is_err(), "{size:?}");
    }
    let reply = chunked("0000000000000005\r\nhello\r\n0\r\n\r\n");
    assert_eq!(body_of(&reply, 100, Over::Fail), Ok(b"hello".to_vec()));
}

#[test]
fn a_chunk_without_its_line_break_or_cut_short_is_an_error() {
    for body in [
        "5\r\nhelloXX0\r\n\r\n",
        "5\r\nhel",
        "5\r\nhello",
        "5\r\nhello\r\n",
        "5\r\nhello\r\n0\r\n",
    ] {
        assert!(
            run(chunked(body).as_bytes(), 100, Over::Fail).is_err(),
            "{body:?}"
        );
    }
}

#[test]
fn a_chunk_size_past_the_cap_is_never_read_past_it() {
    let reply = chunked("ffffffff\r\nabcdefghij");
    assert_eq!(body_of(&reply, 4, Over::Truncate), Ok(b"abcd".to_vec()));
    assert_eq!(
        body_of(&reply, 4, Over::Fail),
        Err("response larger than 0 MB".to_owned())
    );
    let reply = chunked("2\r\nab\r\n3\r\ncdefg\r\n0\r\n\r\n");
    assert_eq!(body_of(&reply, 4, Over::Truncate), Ok(b"abcd".to_vec()));
    assert!(body_of(&reply, 4, Over::Fail).is_err());
}

#[test]
fn chunked_in_one_byte_reads_is_the_same_body() {
    let reply = chunked("3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n");
    let mut connector = fake(reply.as_bytes());
    connector.step = 1;
    let response =
        run_with(&connector, "http://example.com/", &|_| Ok(100), Over::Fail).expect("ok");
    assert_eq!(response.body, b"abcde");
}

#[test]
fn transfer_codings_other_than_one_chunked_or_with_a_length_are_refused() {
    for headers in [
        "Transfer-Encoding: gzip",
        "Transfer-Encoding: gzip, chunked",
        "Transfer-Encoding: identity",
        "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked",
        "Transfer-Encoding: chunked\r\nContent-Length: 5",
    ] {
        let reply = format!("{OK}{headers}\r\n\r\n5\r\nhello\r\n0\r\n\r\n");
        assert!(
            run(reply.as_bytes(), 100, Over::Fail).is_err(),
            "{headers:?}"
        );
    }
}

#[test]
fn a_content_encoding_is_not_undone() {
    let mut reply = format!("{OK}Content-Encoding: gzip\r\nContent-Length: 3\r\n\r\n").into_bytes();
    reply.extend_from_slice(b"\x1f\x8b\x08");
    let response = run(&reply, 100, Over::Fail).expect("a response");
    assert_eq!(response.body, b"\x1f\x8b\x08");
    assert_eq!(response.header("content-encoding").as_deref(), Some("gzip"));
}

// ---- bounds on what a server can make us read

#[test]
fn endless_trailer_lines_are_refused_past_100() {
    let trailers = "T: x\r\n".repeat(100);
    let ok = chunked(&format!("0\r\n{trailers}\r\n"));
    assert!(run(ok.as_bytes(), 100, Over::Fail).is_ok());
    let endless = chunked(&format!(
        "0\r\n{trailers}T: x\r\n{}",
        "T: x\r\n".repeat(50_000)
    ));
    let error = run(endless.as_bytes(), 100, Over::Fail).expect_err("refused");
    assert_eq!(error.to_string(), "got more than 100 trailer lines");
}

#[test]
fn a_trailer_line_has_the_header_line_limit() {
    let line = "x".repeat(65537);
    let reply = chunked(&format!("0\r\n{line}\r\n\r\n"));
    let error = run(reply.as_bytes(), 100, Over::Fail).expect_err("refused");
    assert_eq!(error.to_string(), "got more than 65536 bytes in a line");
}

#[test]
fn a_chunk_extension_is_cut_at_4_kib() {
    let long = format!("5;{}", "e".repeat(4093));
    assert_eq!(long.len(), 4095);
    let ok = chunked(&format!("{long}\r\nhello\r\n0\r\n\r\n"));
    run(ok.as_bytes(), 100, Over::Fail).expect("4096 is allowed");
    let too_long = format!("5;{}", "e".repeat(4094));
    let reply = chunked(&format!("{too_long}\r\nhello\r\n0\r\n\r\n"));
    let error = run(reply.as_bytes(), 100, Over::Fail).expect_err("refused");
    assert_eq!(error.to_string(), "got more than 4096 bytes in a line");
}

#[test]
fn a_bare_cr_in_the_status_line_or_a_header_is_refused() {
    for reply in [
        "HTTP/1.1 200 O\rK\r\n\r\n",
        "HTTP/1.1 200 OK\r\nX-A: a\rb\r\n\r\n",
        "HTTP/1.1 200 OK\r\nX\r-A: a\r\n\r\n",
    ] {
        let error = run(reply.as_bytes(), 100, Over::Fail).expect_err(reply);
        assert_eq!(error.to_string(), "malformed response: a bare CR in a line");
    }
}

#[test]
fn the_body_buffer_is_never_larger_than_the_limit_asks() {
    let body = "a".repeat(100_000);
    let reply = format!("{OK}\r\n{body}");
    let response = run(reply.as_bytes(), 70_000, Over::Truncate).expect("truncated");
    assert_eq!(response.body.len(), 70_000);
    assert!(response.body.capacity() <= 70_000);
}
