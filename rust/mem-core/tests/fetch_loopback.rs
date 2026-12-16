//! End to end `net::fetch::fetch_raw` against a local HTTP server: the real resolver, the real connector and the real
//! client, with the `loopback-seam` feature (the guard accepts loopback only while `MEM_TEST_FETCH_LOOPBACK=1`).
//!
//! `harness = false`, like `headless_run`: the binary first runs the one case that needs the variable absent, then
//! re-runs itself with the variable (and proxy variables pointing at a closed port) set, so the environment is never
//! edited in-process. TLS is not covered here: the connector's own unit tests do it against a local certificate.

use mem_core::net::connect::Direct;
use mem_core::net::fetch::{FetchError, Options, Over, fetch_raw};
use mem_core::platform::resolver::SystemResolver;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SEAM: &str = "MEM_TEST_FETCH_LOOPBACK";

/// What a server sends for a request: pieces, each after a pause.
type Reply = Vec<(Duration, Vec<u8>)>;

struct Server {
    port: u16,
    /// The request heads received, in order.
    heads: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn hits(&self) -> usize {
        self.heads.lock().expect("heads").len()
    }

    fn head(&self, index: usize) -> String {
        self.heads.lock().expect("heads")[index].clone()
    }
}

fn now(bytes: impl Into<Vec<u8>>) -> Reply {
    vec![(Duration::ZERO, bytes.into())]
}

fn page(content_type: &str, body: &str) -> Reply {
    now(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ))
}

fn redirect(status: u16, location: &str) -> Reply {
    now(format!(
        "HTTP/1.1 {status} Moved\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n"
    ))
}

fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// A server on a free loopback port; `handler(request path, hit number)` says what to send.
fn serve(handler: impl Fn(&str, usize) -> Reply + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let heads = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&heads);
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (Ok(mut stream), seen, handler) = (stream, Arc::clone(&seen), Arc::clone(&handler))
            else {
                continue;
            };
            std::thread::spawn(move || {
                let head = read_head(&mut stream);
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let hit = {
                    let mut heads = seen.lock().expect("heads");
                    heads.push(head);
                    heads.len() - 1
                };
                for (pause, bytes) in handler(&path, hit) {
                    std::thread::sleep(pause);
                    if stream.write_all(&bytes).is_err() {
                        return;
                    }
                }
            });
        }
    });
    Server { port, heads }
}

#[allow(clippy::unnecessary_wraps, reason = "the shape `limit_for` has")]
fn unlimited(_: &str) -> Result<usize, String> {
    Ok(1 << 20)
}

fn fetch(url: &str, options: &Options) -> Result<(Vec<u8>, String), FetchError> {
    fetch_raw(url, &unlimited, options, &SystemResolver, &Direct)
}

fn text(result: Result<(Vec<u8>, String), FetchError>) -> String {
    match result {
        Ok((body, kind)) => format!("{kind} | {}", String::from_utf8_lossy(&body)),
        Err(error) => error.to_string(),
    }
}

/// The request is the port's own (Python's header order, plus `Connection: close` so a body without a length ends
/// at the close of this single-use connection); it is not claimed byte-equal to Python's, which sends no
/// `Connection` header.
fn a_200_gives_body_and_type_and_sends_the_request_the_port_builds() {
    let server = serve(|_, _| page("Text/Plain; Charset=UTF-8", "hello"));
    let options = Options {
        user_agent: "agent/1",
        accept: "*/*",
        ..Options::default()
    };
    assert_eq!(
        text(fetch(&server.url("/a%20b"), &options)),
        "text/plain; charset=utf-8 | hello"
    );
    let want = format!(
        "GET /a%20b HTTP/1.1\r\nAccept: */*\r\nUser-Agent: agent/1\r\nHost: 127.0.0.1:{}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        server.port
    );
    assert_eq!(server.head(0), want);
    let _ = fetch(&server.url("/p?q=1#frag"), &Options::default());
    assert!(server.head(1).starts_with("GET /p?q=1 HTTP/1.1\r\n"));
}

fn every_redirect_status_is_followed() {
    for status in [301, 302, 303, 307, 308] {
        let server = serve(move |path, _| match path {
            "/start" => redirect(status, "/dir/../end?x=1#f"),
            "/end?x=1" => page("text/plain", "arrived"),
            other => page("text/plain", other),
        });
        assert_eq!(
            text(fetch(&server.url("/start"), &Options::default())),
            "text/plain | arrived",
            "{status}"
        );
        assert_eq!(server.hits(), 2, "{status}");
    }
}

fn an_absolute_and_a_network_path_location_are_joined() {
    let server = serve(|path, _| match path {
        "/one" => redirect(302, "//127.0.0.1:1/never"),
        "/two" => redirect(302, "http://127.0.0.1:1/never"),
        _ => page("text/plain", "x"),
    });
    // port 1 refuses the connection: the redirect was followed to it, not to this server
    for path in ["/one", "/two"] {
        let got = text(fetch(&server.url(path), &Options::default()));
        assert!(!got.contains("| x"), "{path}: {got}");
        assert_eq!(server.hits(), 1 + usize::from(path == "/two"), "{path}");
    }
}

fn a_chain_up_to_the_limit_ends_and_one_more_is_refused() {
    let server = serve(|path, _| {
        let step: usize = path.trim_start_matches('/').parse().unwrap_or(0);
        if step < 3 {
            redirect(302, &format!("/{}", step + 1))
        } else {
            page("text/plain", "end")
        }
    });
    assert_eq!(
        text(fetch(&server.url("/0"), &Options::default())),
        "text/plain | end"
    );
    assert_eq!(server.hits(), 4);
    let short = Options {
        max_redirects: 2,
        ..Options::default()
    };
    let before = server.hits();
    assert_eq!(text(fetch(&server.url("/0"), &short)), "too many redirects");
    assert_eq!(server.hits() - before, 3);
    let long = Options {
        max_redirects: 10,
        ..Options::default()
    };
    assert_eq!(text(fetch(&server.url("/0"), &long)), "text/plain | end");
}

fn a_location_that_cannot_be_followed_ends_the_fetch() {
    let server = serve(|path, _| match path {
        "/none" => now("HTTP/1.1 302 Found\r\nContent-Length: 0\r\n\r\n"),
        "/empty" => now("HTTP/1.1 302 Found\r\nLocation:\r\nContent-Length: 0\r\n\r\n"),
        "/two" => {
            now("HTTP/1.1 302 Found\r\nLocation: /a\r\nlocation: /b\r\nContent-Length: 0\r\n\r\n")
        }
        "/latin" => {
            now(b"HTTP/1.1 302 Found\r\nLocation: /caf\xe9\r\nContent-Length: 0\r\n\r\n".to_vec())
        }
        "/ftp" => redirect(302, "ftp://127.0.0.1/x"),
        "/creds" => redirect(302, "http://user:pw@127.0.0.1/x"),
        "/space" => redirect(302, "/a b"),
        _ => page("text/plain", "x"),
    });
    for (path, want) in [
        ("/none", "redirect without a location (302)"),
        ("/empty", "redirect without a location (302)"),
        ("/two", "redirect with more than one location"),
        ("/latin", "redirect location is not ASCII"),
        ("/ftp", "only http and https URLs are fetched"),
        ("/creds", "a URL with credentials is refused"),
        ("/space", "invalid URL: bad character in the request target"),
    ] {
        assert_eq!(
            text(fetch(&server.url(path), &Options::default())),
            want,
            "{path}"
        );
    }
}

fn a_status_other_than_200_fails_with_it() {
    let server = serve(|_, hit| {
        now(format!(
            "HTTP/1.1 {} X\r\nContent-Length: 0\r\n\r\n",
            [404, 500, 304][hit]
        ))
    });
    for want in ["HTTP 404", "HTTP 500", "HTTP 304"] {
        assert_eq!(text(fetch(&server.url("/"), &Options::default())), want);
    }
}

fn the_byte_limit_truncates_or_fails() {
    let server = serve(|_, _| page("text/plain", "0123456789"));
    let small = |_: &str| Ok(4);
    for (over, want) in [
        (Over::Truncate, "text/plain | 0123".to_owned()),
        (Over::Fail, "response larger than 0 MB".to_owned()),
    ] {
        let options = Options {
            over,
            ..Options::default()
        };
        let got = fetch_raw(&server.url("/"), &small, &options, &SystemResolver, &Direct);
        assert_eq!(text(got), want);
    }
}

fn the_deadline_spans_hops_and_cuts_a_dripping_body() {
    let slow = serve(|path, _| {
        let step: usize = path.trim_start_matches('/').parse().unwrap_or(0);
        let mut reply = redirect(302, &format!("/{}", step + 1));
        reply.insert(0, (Duration::from_millis(250), Vec::new()));
        reply
    });
    let options = Options {
        deadline: Duration::from_millis(600),
        max_redirects: 10,
        ..Options::default()
    };
    let started = Instant::now();
    assert_eq!(
        text(fetch(&slow.url("/0"), &options)),
        "total time limit passed"
    );
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(slow.hits() <= 3, "{}", slow.hits());

    let drip = serve(|_, _| {
        let mut reply = now("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n");
        reply.extend((0..40).map(|_| (Duration::from_millis(100), b"x".to_vec())));
        reply
    });
    let options = Options {
        deadline: Duration::from_millis(500),
        ..Options::default()
    };
    let started = Instant::now();
    assert_eq!(
        text(fetch(&drip.url("/"), &options)),
        "total time limit passed"
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

fn the_sandbox_refuses_before_connecting() {
    let server = serve(|_, _| page("text/plain", "x"));
    let options = Options {
        sandboxed: true,
        ..Options::default()
    };
    assert_eq!(
        text(fetch(&server.url("/"), &options)),
        "network access is off in this session"
    );
    assert_eq!(server.hits(), 0);
}

/// The child runs with `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` pointing at a closed port: a client that read
/// them would fail to connect.
fn proxy_variables_are_ignored() {
    assert!(std::env::var("HTTPS_PROXY").is_ok_and(|v| v.contains("127.0.0.1")));
    let server = serve(|_, _| page("text/plain", "direct"));
    assert_eq!(
        text(fetch(&server.url("/"), &Options::default())),
        "text/plain | direct"
    );
}

/// Run in the parent, without the variable: the seam is closed and loopback is refused like any private address.
fn loopback_is_refused_without_the_variable() {
    assert!(std::env::var(SEAM).is_err());
    let server = serve(|_, _| page("text/plain", "x"));
    assert_eq!(
        text(fetch(&server.url("/"), &Options::default())),
        "127.0.0.1 resolves to a non-public address"
    );
    assert_eq!(server.hits(), 0);
}

fn run_cases(cases: &[(&str, fn())], filter: Option<&str>) -> usize {
    let mut failed = 0;
    for &(name, case) in cases {
        if filter.is_some_and(|f| !name.contains(f)) {
            continue;
        }
        let outcome = std::panic::catch_unwind(case);
        failed += usize::from(outcome.is_err());
        let mark = if outcome.is_ok() { "ok" } else { "FAILED" };
        writeln!(std::io::stdout(), "test {name} ... {mark}").expect("stdout");
    }
    failed
}

fn main() {
    let filter = std::env::args().nth(1).filter(|arg| !arg.starts_with('-'));
    if std::env::var(SEAM).is_err() {
        let closed = TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        let proxy = format!("http://127.0.0.1:{closed}");
        let mut failed = run_cases(
            &[(
                "loopback_is_refused_without_the_variable",
                loopback_is_refused_without_the_variable,
            )],
            filter.as_deref(),
        );
        let mut again = Command::new(std::env::current_exe().expect("exe"));
        again.args(std::env::args().skip(1)).env(SEAM, "1");
        for name in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            again.env(name, &proxy);
        }
        failed += usize::from(!again.status().expect("re-run").success());
        std::process::exit(i32::from(failed != 0));
    }
    let cases: [(&str, fn()); 10] = [
        (
            "a_200_gives_body_and_type_and_sends_the_request_the_port_builds",
            a_200_gives_body_and_type_and_sends_the_request_the_port_builds,
        ),
        (
            "every_redirect_status_is_followed",
            every_redirect_status_is_followed,
        ),
        (
            "an_absolute_and_a_network_path_location_are_joined",
            an_absolute_and_a_network_path_location_are_joined,
        ),
        (
            "a_chain_up_to_the_limit_ends_and_one_more_is_refused",
            a_chain_up_to_the_limit_ends_and_one_more_is_refused,
        ),
        (
            "a_location_that_cannot_be_followed_ends_the_fetch",
            a_location_that_cannot_be_followed_ends_the_fetch,
        ),
        (
            "a_status_other_than_200_fails_with_it",
            a_status_other_than_200_fails_with_it,
        ),
        (
            "the_byte_limit_truncates_or_fails",
            the_byte_limit_truncates_or_fails,
        ),
        (
            "the_deadline_spans_hops_and_cuts_a_dripping_body",
            the_deadline_spans_hops_and_cuts_a_dripping_body,
        ),
        (
            "the_sandbox_refuses_before_connecting",
            the_sandbox_refuses_before_connecting,
        ),
        ("proxy_variables_are_ignored", proxy_variables_are_ignored),
    ];
    let failed = run_cases(&cases, filter.as_deref());
    std::process::exit(i32::from(failed != 0));
}
