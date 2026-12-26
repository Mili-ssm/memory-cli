//! Each paid pass of this folder against a state file it cannot use: a folder in place of the file, or broken JSON.
//! It says which file, writes nothing over it and starts no session.

use super::digest::{Params, digest_auto};
use super::fill::auto::{Call, fill_with};
use super::fill::{Host, Tool};
use super::reword::auto::{Options, reword_with};
use mem_core::config::Env;
use mem_core::corroborate::Spend;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

fn no_session(_: Call<'_>, _: &mut Spend) -> Result<super::ask_file::Asked, mem_core::py::PyError> {
    panic!("a paid session was started")
}

/// `file` of a fresh state folder made unusable in both ways; `stopped` of the pass on each.
fn stops(file: &str, pass: impl Fn(&Host<'_>) -> Option<String>) {
    for broken in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().to_str().unwrap();
        let env = Env::from_pairs([("HOME", home), ("USERPROFILE", home)]);
        let cdir = temp.path().join("state");
        fs::create_dir(&cdir).unwrap();
        let path = cdir.join(file);
        if broken {
            fs::write(&path, "{").unwrap();
        } else {
            fs::create_dir(&path).unwrap();
        }
        let process = HashMap::new();
        let host = Host {
            env: &env,
            process: &process,
            cdir: &cdir,
        };
        let why = pass(&host).expect("the pass stops");
        assert!(
            why.contains(file) && why.contains("cannot be read"),
            "{why}"
        );
        assert!(kept(&path, broken), "{file} was written over");
    }
}

fn kept(path: &Path, broken: bool) -> bool {
    if broken {
        fs::read_to_string(path).is_ok_and(|text| text == "{")
    } else {
        path.is_dir()
    }
}

fn tool() -> Tool {
    Tool {
        mem: "no-mem".into(),
        env: HashMap::new(),
    }
}

fn fill(host: &Host<'_>) -> Option<String> {
    let done = fill_with(host, &tool(), true, 0.1, &mut no_session);
    done.expect("a report").stopped
}

fn reword(host: &Host<'_>) -> Option<String> {
    let options = Options::default();
    let done = reword_with(host, &tool(), true, 0.1, &options, &mut no_session);
    done.expect("a report").stopped
}

fn digest(host: &Host<'_>) -> Option<String> {
    let params = Params {
        claude: Some("no-claude".to_owned()),
        runner: None,
        budget: 0.1,
        apply: true,
        sheet: None,
    };
    let done = digest_auto(&params, host.cdir, host.env);
    done.expect("a result").stopped
}

#[test]
fn fill_attempts() {
    stops("fill-attempts.json", fill);
}

#[test]
fn reword_attempts() {
    stops("reword-attempts.json", reword);
}

#[test]
fn digest_attempts() {
    stops("digest-attempts.json", digest);
}

#[test]
fn the_status_file() {
    stops("status.json", fill);
    stops("status.json", reword);
    stops("status.json", digest);
}

#[test]
fn the_digest_file() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let path = data.join("rules-digest.json");
    fs::create_dir_all(&path).unwrap();
    let env = Env::from_pairs([("MEM_DATA", data.to_str().unwrap())]);
    let process = HashMap::new();
    let host = Host {
        env: &env,
        process: &process,
        cdir: &temp.path().join("state"),
    };
    let why = digest(&host).expect("the pass stops");
    assert!(why.contains("rules-digest.json cannot be read"), "{why}");
}
