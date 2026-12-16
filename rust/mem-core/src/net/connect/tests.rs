use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::thread;
use std::time::{Duration, Instant};

use super::*;

fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

#[test]
fn a_plain_connection_goes_to_the_address_and_carries_bytes_both_ways() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("a client");
        let mut got = [0_u8; 4];
        peer.read_exact(&mut got).expect("the request");
        peer.write_all(&got).expect("the echo");
    });
    let mut stream = Direct
        .connect(address, None, Duration::from_secs(5), far())
        .expect("connects");
    stream.write_all(b"ping").expect("writes");
    let mut echoed = [0_u8; 4];
    stream.read_exact(&mut echoed).expect("reads");
    assert_eq!(&echoed, b"ping");
    server.join().expect("the server ends");
}

#[test]
fn a_silent_peer_makes_a_read_time_out_instead_of_hanging() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let mut stream = Direct
        .connect(address, None, Duration::from_millis(200), far())
        .expect("connects (the backlog accepts)");
    let mut byte = [0_u8; 1];
    let error = stream.read(&mut byte).expect_err("nothing is sent");
    assert!(
        matches!(
            error.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ),
        "{error}"
    );
}

#[test]
fn a_tls_name_the_library_cannot_parse_is_refused_before_any_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address: SocketAddr = listener.local_addr().expect("its address");
    let error = Direct
        .connect(address, Some("not a name"), Duration::from_secs(5), far())
        .err()
        .expect("refused");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn a_certificate_that_does_not_verify_is_an_error_never_a_connection() {
    // The peer speaks no TLS at all; the handshake cannot succeed, and there is no fallback to plain bytes.
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("a client");
        let mut hello = [0_u8; 5];
        let _ = peer.read(&mut hello);
        let _ = peer.write_all(b"HTTP/1.1 200 OK\r\n\r\nplain");
    });
    let mut stream = Direct
        .connect(address, Some("example.com"), Duration::from_secs(5), far())
        .expect("the handshake starts lazily");
    let mut text = Vec::new();
    let error = stream
        .write_all(b"GET / HTTP/1.1\r\n\r\n")
        .and_then(|()| stream.read_to_end(&mut text));
    assert!(
        error.is_err() || text.is_empty(),
        "plain bytes came through: {text:?}"
    );
    server.join().expect("the server ends");
}

fn is_timeout(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::TimedOut
}

#[test]
fn a_deadline_cuts_a_silent_read_short_of_the_per_operation_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let start = Instant::now();
    let mut stream = Direct
        .connect(
            address,
            None,
            Duration::from_secs(30),
            start + Duration::from_millis(300),
        )
        .expect("connects");
    let error = stream.read(&mut [0_u8; 1]).expect_err("nothing is sent");
    assert!(is_timeout(&error), "{error}");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_deadline_already_past_refuses_before_connecting() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let error = Direct
        .connect(address, None, Duration::from_secs(30), Instant::now())
        .err()
        .expect("refused");
    assert!(is_timeout(&error), "{error}");
}

#[test]
fn a_peer_dripping_a_byte_inside_every_timeout_still_ends_at_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("a client");
        while peer.write_all(b"x").is_ok() {
            thread::sleep(Duration::from_millis(50));
        }
    });
    let start = Instant::now();
    let mut stream = Direct
        .connect(
            address,
            None,
            Duration::from_secs(10),
            start + Duration::from_secs(1),
        )
        .expect("connects");
    let error = stream.read_to_end(&mut Vec::new()).expect_err("never ends");
    assert!(is_timeout(&error), "{error}");
    assert!(
        start.elapsed() < Duration::from_secs(6),
        "{:?}",
        start.elapsed()
    );
    drop(stream);
    server.join().expect("the server ends");
}

#[test]
fn a_tls_record_dripped_a_byte_at_a_time_cannot_stall_the_handshake_past_the_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let address = listener.local_addr().expect("its address");
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("a client");
        // a handshake record header claiming 16 KiB, then its body one byte at a time
        let mut sent = peer.write_all(&[0x16, 0x03, 0x03, 0x40, 0x00]).is_ok();
        while sent {
            thread::sleep(Duration::from_millis(50));
            sent = peer.write_all(&[0x01]).is_ok();
        }
    });
    let start = Instant::now();
    let mut stream = Direct
        .connect(
            address,
            Some("example.com"),
            Duration::from_secs(10),
            start + Duration::from_secs(1),
        )
        .expect("the handshake starts lazily");
    let error = stream
        .write_all(b"GET / HTTP/1.1\r\n\r\n")
        .and_then(|()| stream.read(&mut [0_u8; 1]).map(|_| ()))
        .expect_err("never completes");
    assert!(is_timeout(&error), "{error}");
    assert!(
        start.elapsed() < Duration::from_secs(6),
        "{:?}",
        start.elapsed()
    );
    drop(stream);
    server.join().expect("the server ends");
}
