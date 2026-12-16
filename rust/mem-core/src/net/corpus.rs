//! The shared corpus `tests/architecture/net_guard_corpus.json`: Python's verdicts (3.12 and the generator's
//! current Python, 3.15) on addresses, URLs and redirect joins. The Rust port may refuse more than Python and must
//! never accept what either version refuses; the test lists every extra refusal.
//! `tests/architecture/test_net_guard_corpus.py` keeps the file equal to what Python says today.

use std::collections::BTreeMap;

use serde_json::Value;

use super::guard::{Checked, GuardError, checked_address};
use super::ip::{self, is_public};
use super::resolver::{FakeResolver, typed};
use super::url;

const CORPUS: &str = include_str!("../../../../tests/architecture/net_guard_corpus.json");

/// The verdict lines of both Python versions for one input.
fn columns<'a>(corpus: &'a Value, group: &str) -> (&'a Vec<Value>, &'a Vec<Value>) {
    let get = |version: &str| {
        corpus["verdicts"][version][group]
            .as_array()
            .expect("a verdict column")
    };
    (get("3.12"), get("current"))
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

fn corpus() -> Value {
    serde_json::from_str(CORPUS).expect("a JSON corpus")
}

/// Extra refusals by reason, with their first examples.
#[derive(Default)]
struct Extras(BTreeMap<String, Vec<String>>);

impl Extras {
    fn add(&mut self, reason: &str, example: &str) {
        self.0
            .entry(reason.to_owned())
            .or_default()
            .push(example.to_owned());
    }

    fn total(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }

    #[expect(
        clippy::print_stderr,
        reason = "the listing the port report quotes; read with `cargo test -- --nocapture`"
    )]
    fn list(&self, group: &str) {
        eprintln!("net corpus, {group}: {} extra refusals", self.total());
        for (reason, rows) in &self.0 {
            let shown: Vec<String> = rows.iter().take(6).map(|r| format!("{r:?}")).collect();
            eprintln!("  {} x {reason}: {}", rows.len(), shown.join(", "));
        }
    }
}

#[test]
fn an_address_python_calls_private_is_never_public_here() {
    let corpus = corpus();
    let inputs = corpus["addresses"].as_array().expect("addresses");
    let (v312, current) = columns(&corpus, "addresses");
    assert!(
        inputs.len() >= 2000,
        "the corpus is too small: {}",
        inputs.len()
    );
    let mut extras = Extras::default();
    let mut public = 0;
    for (at, input) in inputs.iter().enumerate() {
        let address = text(input);
        let verdicts = (text(&v312[at]), text(&current[at]));
        let ours = typed(address, 0).is_some_and(|a| is_public(a.ip()));
        if verdicts != ("public", "public") {
            assert!(
                !ours,
                "{address:?}: Python says {verdicts:?}, the port says public"
            );
        } else if ours {
            public += 1;
        } else {
            extras.add(&address_class(address), address);
        }
    }
    extras.list("addresses");
    assert!(
        public > 500,
        "too few public addresses reached the check: {public}"
    );
    // every extra refusal is a table entry the port adds on purpose
    assert!(
        extras.0.keys().all(|reason| reason != "other"),
        "{:?}",
        extras.0
    );
}

/// Which table entry the port adds on purpose holds a public-for-Python address.
fn address_class(address: &str) -> String {
    let Some(ip::Ip::V6(v6)) = ip::parse(address.split('%').next().unwrap_or_default()) else {
        return "other".to_owned();
    };
    if v6 >> 112 == 0x5f00 {
        "5f00::/16".to_owned()
    } else if v6 >> 118 == 0x3fb {
        "fec0::/10".to_owned()
    } else if v6 >> 32 == 0xffff << 32 {
        "::ffff:0:0:0/96".to_owned()
    } else {
        "other".to_owned()
    }
}

/// Python's verdict on a URL as `(kind, rest)`.
fn verdict(line: &str) -> (&str, &str) {
    line.split_once('\t').unwrap_or((line, ""))
}

/// A refusal reason that exists only because the port is stricter than Python.
fn stricter(error: &GuardError) -> bool {
    let GuardError::Refused(text) = error else {
        return false;
    };
    text.starts_with("invalid URL") || text == "unsupported host form"
}

/// Python's `ok<TAB>host<TAB>port<TAB>address` line against a checked target: the address as a value, not as text
/// (Python writes `::ffff:808:808` where Rust writes `::ffff:8.8.8.8`).
fn same_target(got: &Checked, line: &str) -> bool {
    let fields: Vec<&str> = line.split('\t').collect();
    let [_, host, port, address] = fields[..] else {
        return false;
    };
    host == got.host()
        && port == got.port().to_string()
        && typed(address, got.port()).is_some_and(|a| a == got.address())
}

/// What sets the host of an accepted row apart, for the extra-refusal listing (`ok<TAB>host<TAB>port<TAB>address`).
fn host_class(line: &str) -> &'static str {
    let host = line.split('\t').nth(1).unwrap_or_default();
    if !host.is_ascii() {
        "non-ASCII"
    } else if host.contains('\\') {
        "backslash"
    } else if host.contains('%') && !host.contains(':') {
        "percent escape"
    } else if host.contains(':') {
        "IPv6 zone or IPvFuture"
    } else {
        "punctuation or space"
    }
}

#[test]
fn a_url_python_refuses_is_refused_here_and_one_it_accepts_resolves_the_same() {
    let corpus = corpus();
    let inputs = corpus["urls"].as_array().expect("urls");
    let (v312, current) = columns(&corpus, "urls");
    assert!(
        inputs.len() >= 500,
        "the corpus is too small: {}",
        inputs.len()
    );
    let mut extras = Extras::default();
    let mut accepted = 0;
    for (at, input) in inputs.iter().enumerate() {
        let url_text = text(&input["url"]);
        let hop = usize::try_from(input["hop"].as_u64().expect("a hop")).expect("a small hop");
        let allowed: Vec<String> = input["allowed"]
            .as_array()
            .expect("allowed")
            .iter()
            .map(|h| text(h).to_owned())
            .collect();
        let (a, b) = (text(&v312[at]), text(&current[at]));
        let ours = checked_address(url_text, hop, &allowed, &FakeResolver);
        let context = format!("{url_text:?} hop {hop} allowed {allowed:?}: Python {a:?} / {b:?}");
        if verdict(a).0 != "ok" || verdict(b).0 != "ok" {
            let error = ours
                .as_ref()
                .expect_err(&format!("accepted what Python refuses, {context}"));
            for python in [a, b] {
                // the same message wherever Python has one and the port is not stricter
                if let ("refused" | "failed", message) = verdict(python)
                    && !stricter(error)
                {
                    assert_eq!(error.to_string(), message, "{context}");
                }
            }
            continue;
        }
        assert_eq!(
            a, b,
            "the two Python versions disagree on an accepted URL: {context}"
        );
        match ours {
            Ok(got) => {
                assert!(same_target(&got, a), "{context}: got {got:?}");
                accepted += 1;
            }
            Err(error) => extras.add(&format!("{error}: {}", host_class(a)), url_text),
        }
    }
    extras.list("urls");
    assert!(accepted > 150, "too few URLs reached the check: {accepted}");
    assert!(
        extras.total() < 150,
        "the port refuses {} URLs Python accepts",
        extras.total()
    );
}

#[test]
fn a_redirect_joins_as_python_3_12_and_never_reaches_a_host_either_python_refuses() {
    let corpus = corpus();
    let inputs = corpus["joins"].as_array().expect("joins");
    let results = |version: &str| {
        corpus["verdicts"][version]["joins"]
            .as_array()
            .expect("joins")
            .clone()
    };
    let (old, new) = (results("3.12"), results("current"));
    assert!(
        inputs.len() >= 300,
        "the corpus is too small: {}",
        inputs.len()
    );
    let mut extras = Extras::default();
    let mut differ_from_current = 0;
    for (at, input) in inputs.iter().enumerate() {
        let (base, rel) = (text(&input["base"]), text(&input["rel"]));
        let context = format!("join({base:?}, {rel:?})");
        if old[at]["joined"] != new[at]["joined"] {
            differ_from_current += 1;
        }
        let ours = url::join(base, rel);
        match (&ours, old[at]["joined"].as_str()) {
            (Ok(got), Some(want)) => assert_eq!(got, want, "{context}"),
            (Ok(got), None) => panic!("{context} joined to {got:?} where Python raises"),
            (Err(why), Some(_)) => extras.add(&format!("a join refused: {why}"), &context),
            (Err(_), None) => {}
        }
        // what the follower would connect to (hop 1: no allow list)
        let guarded = ours
            .map_err(|e| GuardError::Refused(e.to_string()))
            .and_then(|joined| checked_address(&joined, 1, &[], &FakeResolver));
        for column in [&old, &new] {
            let line = text(&column[at]["guard"]);
            if verdict(line).0 == "ok" {
                if let Ok(got) = &guarded {
                    assert!(same_target(got, line), "{context}: got {got:?}");
                }
            } else {
                assert!(
                    guarded.is_err(),
                    "{context} reaches a host Python refuses: {line:?}"
                );
            }
        }
    }
    extras.list("joins");
    // only a base or a target with a non-ASCII authority is refused
    assert!(
        extras.0.keys().all(|reason| reason.contains("non-ASCII")),
        "{:?}",
        extras.0.keys()
    );
    assert!(
        differ_from_current > 0,
        "the corpus lost its 3.12 / 3.15 differences"
    );
}
