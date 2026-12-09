//! Integration test of the headless runner: it spawns real processes (owner ruling D6: processes only in
//! `tests/`). The test binary is its own fake `claude`: with `MEM_TEST_FAKE_CHILD` set it acts as the child
//! named there instead of running the cases, so no `sh` is needed and Windows runs the same cases.
//!
//! `harness = false`: a libtest binary prints its own banner to stdout, which the child's output must not carry.

use mem_core::headless::{Errors, Raw, RunError, run_raw};
use mem_core::platform::capture::run_captured;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const MODE: &str = "MEM_TEST_FAKE_CHILD";
const MARKER: &str = "MEM_TEST_HEARTBEAT";
const CLEANUP: Duration = Duration::from_secs(120);

fn emit(bytes: &[u8]) {
    let mut out = std::io::stdout();
    out.write_all(bytes).expect("write");
    out.flush().expect("flush");
}

fn hang() -> ! {
    std::thread::sleep(CLEANUP);
    std::process::exit(9)
}

/// The fake child: what each mode does once started.
fn child(mode: &str) -> ! {
    match mode {
        "stream" => {
            emit(b"{\"type\":\"result\",\"result\":\"ok\",\"total_cost_usd\":0.5}\r\n");
            std::process::exit(3)
        }
        "echo" => {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).expect("stdin");
            emit(&input);
            std::process::exit(0)
        }
        "hang" => hang(),
        "partial" => {
            emit(b"ok\r\n\xe2\x82");
            hang()
        }
        "grandchild" => {
            let exe = std::env::current_exe().expect("exe");
            #[expect(
                clippy::zombie_processes,
                reason = "the parent is killed while its grandchild runs: that is the case under test"
            )]
            let _grandchild = Command::new(exe)
                .env(MODE, "beat")
                .spawn()
                .expect("grandchild");
            emit(b"started\n");
            hang()
        }
        "beat" => {
            // a descendant that holds the inherited pipes and proves it lives by appending to a file
            let path = std::env::var_os(MARKER).expect("marker");
            let end = Instant::now() + CLEANUP;
            while Instant::now() < end {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .expect("marker file");
                file.write_all(b".").expect("beat");
                drop(file);
                std::thread::sleep(Duration::from_millis(50));
            }
            std::process::exit(9)
        }
        other => panic!("unknown mode {other}"),
    }
}

fn env_for(mode: &str, marker: Option<&Path>) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = std::env::vars()
        .filter(|(name, _)| name == "SystemRoot" || name == "PATH")
        .collect();
    env.insert(MODE.to_owned(), mode.to_owned());
    if let Some(marker) = marker {
        env.insert(MARKER.to_owned(), marker.to_string_lossy().into_owned());
    }
    env
}

fn exe() -> Vec<String> {
    vec![
        std::env::current_exe()
            .expect("exe")
            .to_string_lossy()
            .into_owned(),
    ]
}

fn run(mode: &str, timeout: Duration, errors: Errors) -> Raw {
    let cwd = std::env::temp_dir();
    match run_raw(
        &exe(),
        &cwd,
        &env_for(mode, None),
        timeout,
        errors,
        &Instant::now,
    ) {
        Ok(raw) => raw,
        Err(RunError::Io(error)) => panic!("{error}"),
        Err(RunError::Decode(error)) => panic!("{error}"),
    }
}

fn finished_output_is_decoded_with_its_exit_code() {
    let raw = run("stream", Duration::from_secs(60), Errors::Strict);
    assert!(!raw.timed_out);
    assert_eq!(raw.returncode, Some(3));
    assert_eq!(
        raw.stdout,
        "{\"type\":\"result\",\"result\":\"ok\",\"total_cost_usd\":0.5}\n"
    );
}

fn the_stdin_bytes_reach_the_child() {
    let cwd = std::env::temp_dir();
    let done = run_captured(
        &exe(),
        &cwd,
        &env_for("echo", None),
        Some("prompt\nwith lines ü".as_bytes()),
        Duration::from_secs(60),
        &Instant::now,
    )
    .expect("run");
    assert_eq!(done.stdout, "prompt\nwith lines ü".as_bytes());
    assert!(!done.timed_out);
}

fn a_timeout_kills_the_child_and_returns_what_it_wrote() {
    let started = Instant::now();
    let raw = run("hang", Duration::from_millis(500), Errors::Strict);
    assert!(raw.timed_out);
    assert_eq!(raw.stdout, "");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the kill did not end the wait"
    );
}

fn a_multibyte_character_cut_by_the_kill_is_dropped() {
    for errors in [Errors::Strict, Errors::Replace] {
        let raw = run("partial", Duration::from_secs(2), errors);
        assert!(raw.timed_out);
        assert_eq!(raw.stdout, "ok\n");
    }
}

fn a_timeout_kills_the_grandchildren_too() {
    let dir = tempfile::tempdir().expect("tempdir");
    let marker: PathBuf = dir.path().join("beats");
    let raw = run_raw(
        &exe(),
        dir.path(),
        &env_for("grandchild", Some(&marker)),
        Duration::from_secs(2),
        Errors::Strict,
        &Instant::now,
    )
    .unwrap_or_else(|_| panic!("run_raw failed"));
    assert!(raw.timed_out);
    assert_eq!(raw.stdout, "started\n");
    let size = || std::fs::metadata(&marker).map_or(0, |meta| meta.len());
    let beats = size();
    assert!(beats > 0, "the grandchild never started");
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(size(), beats, "the grandchild outlived the kill");
}

fn main() {
    if let Ok(mode) = std::env::var(MODE) {
        child(&mode);
    }
    let cases: [(&str, fn()); 5] = [
        (
            "finished_output_is_decoded_with_its_exit_code",
            finished_output_is_decoded_with_its_exit_code,
        ),
        (
            "the_stdin_bytes_reach_the_child",
            the_stdin_bytes_reach_the_child,
        ),
        (
            "a_timeout_kills_the_child_and_returns_what_it_wrote",
            a_timeout_kills_the_child_and_returns_what_it_wrote,
        ),
        (
            "a_multibyte_character_cut_by_the_kill_is_dropped",
            a_multibyte_character_cut_by_the_kill_is_dropped,
        ),
        (
            "a_timeout_kills_the_grandchildren_too",
            a_timeout_kills_the_grandchildren_too,
        ),
    ];
    let filter = std::env::args().nth(1).filter(|arg| !arg.starts_with('-'));
    let mut failed = 0;
    for (name, case) in cases {
        if filter
            .as_ref()
            .is_some_and(|wanted| !name.contains(wanted.as_str()))
        {
            continue;
        }
        let ok = std::panic::catch_unwind(case).is_ok();
        let mut out = std::io::stdout();
        let _ = writeln!(out, "test {name} ... {}", if ok { "ok" } else { "FAILED" });
        failed += i32::from(!ok);
    }
    std::process::exit(i32::from(failed > 0));
}
