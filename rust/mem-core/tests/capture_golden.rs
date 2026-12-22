//! The pure core of `mem-capture` against what Python 3.12 gave for a corpus of transcripts (Claude and Codex, odd
//! bytes, line endings and limits), model answers and recorded memories (`tests/golden/capture/cases.json`, made
//! by `generate.py` beside it): every ported function on hostile input. A lone surrogate is the one known
//! difference (a Rust `String` cannot hold it) and has its own unit test.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mem_core::capture::apply::{
    Applied, confirm_cmd, failed_reason, mem_result, remember_cmd, seen_on,
};
use mem_core::capture::parts::bodies;
use mem_core::capture::prompt::{BRIEF, listed, parent_claims, recorded_lines, rules_text};
use mem_core::capture::{EXTRACT_LIMIT, Kept, counts, extract_limited, outcome, parts, validate};
use mem_core::memories::{Memory, Scope};
use mem_core::py::json::value::{PyValue, parse_value_state};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;

fn cases() -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/capture/cases.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("the golden file"))
            .expect("JSON")
    })
}

fn list(name: &str) -> &'static Vec<Value> {
    cases()[name]
        .as_array()
        .unwrap_or_else(|| panic!("{name} is a list"))
}

fn text(v: &Value) -> &str {
    v.as_str().expect("a string")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("a list")
        .iter()
        .map(|s| text(s).to_owned())
        .collect()
}

fn bytes_of(b64: &Value) -> Vec<u8> {
    STANDARD.decode(text(b64)).expect("base64")
}

#[test]
fn extract_matches_python_on_every_transcript_and_window() {
    let transcripts = &cases()["transcripts"];
    let mut checked = 0;
    for case in list("extract") {
        let name = text(&case["name"]);
        let data = bytes_of(&transcripts[name]);
        let since = usize::try_from(case["since"].as_u64().expect("since")).expect("fits");
        let limit = usize::try_from(case["limit"].as_u64().expect("limit")).expect("fits");
        let forward = case["forward"].as_bool().expect("forward");
        let got = extract_limited(&data[..], since, forward, limit).expect("a slice reads");
        let label = format!("{name} since={since} forward={forward} limit={limit}");
        assert_eq!(got.text, text(&case["text"]), "text of {label}");
        assert_eq!(
            got.last as u64,
            case["last"].as_u64().expect("last"),
            "last of {label}"
        );
        assert_eq!(
            got.skipped as u64,
            case["skipped"].as_u64().expect("skipped"),
            "skipped of {label}"
        );
        assert_eq!(
            got.more,
            case["more"].as_bool().expect("more"),
            "more of {label}"
        );
        checked += 1;
    }
    assert!(checked > 100, "the corpus is read");
    assert_eq!(
        cases()["limits"]["extract"].as_u64(),
        Some(EXTRACT_LIMIT as u64)
    );
}

#[test]
fn parts_counts_bodies_and_outcome_match_python() {
    for case in list("parts") {
        let size = usize::try_from(case["size"].as_u64().expect("size")).expect("fits");
        assert_eq!(
            parts(text(&case["text"]), size),
            strings(&case["pieces"]),
            "parts at {size}"
        );
    }
    for case in list("counts") {
        let got: BTreeMap<_, _> = counts(text(&case["text"])).into_iter().collect();
        let want: BTreeMap<&str, u64> = case["counts"]
            .as_object()
            .expect("an object")
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_u64().expect("count")))
            .collect();
        let got: BTreeMap<&str, u64> = got.into_iter().map(|(k, v)| (k, v as u64)).collect();
        assert_eq!(got, want, "counts of {:?}", case["text"]);
    }
    for case in list("bodies") {
        let got: Vec<Value> = bodies(text(&case["text"]))
            .into_iter()
            .map(|(k, b)| json!([k, b]))
            .collect();
        assert_eq!(
            &got,
            case["bodies"].as_array().expect("list"),
            "bodies of {:?}",
            case["text"]
        );
    }
    for case in list("outcomes") {
        assert_eq!(outcome(text(&case["signal"])), text(&case["outcome"]));
    }
}

fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .expect("a list")
        .iter()
        .map(|p| (text(&p[0]).to_owned(), text(&p[1]).to_owned()))
        .collect()
}

fn to_value(v: &PyValue) -> Value {
    serde_json::from_str(&v.dumps(mem_core::py::json::Mode::Utf8)).expect("JSON")
}

fn kept_json(k: &Kept) -> Value {
    json!({
        "kind": k.kind, "signal": k.signal, "reach": k.reach, "weight": k.weight, "form": k.form,
        "claim": k.claim, "context": k.context, "evidence": k.evidence, "same_as": k.same_as,
    })
}

#[test]
fn validate_matches_python_kept_dropped_and_reasons() {
    for case in list("validate") {
        let candidates = parse_value_state(text(&case["candidates"]))
            .expect("held")
            .expect("JSON");
        let (kept, dropped) = validate(
            &candidates,
            text(&case["extract"]),
            &strings(&case["recorded"]),
            &pairs(&case["handles"]),
            &strings(&case["parents"]),
        );
        let kept: Vec<Value> = kept.iter().map(kept_json).collect();
        let dropped: Vec<Value> = dropped
            .iter()
            .map(|d| json!({"candidate": to_value(&d.candidate), "reason": d.reason}))
            .collect();
        assert_eq!(
            &kept,
            case["kept"].as_array().expect("list"),
            "kept of {}",
            case["candidates"]
        );
        assert_eq!(
            &dropped,
            case["dropped"].as_array().expect("list"),
            "dropped of {}",
            case["candidates"]
        );
    }
}

fn memory(spec: &Value, scope: Scope) -> Memory {
    let mut m = Memory::base(scope, text(&spec["handle"]));
    text(&spec["claim"]).clone_into(&mut m.claim);
    let date = |key: &str| spec[key].as_str().map(str::to_owned);
    m.created = date("created");
    m.valid_until = date("valid_until");
    m.owner_confirmed = date("owner_confirmed");
    m.error = date("error");
    m.origin = (spec["origin"].as_str() == Some("transcript")).then_some("transcript");
    if let Some(status) = spec["status"].as_str() {
        m.status = if status == "refuted" {
            "refuted"
        } else {
            "active"
        };
    }
    m
}

fn memories(specs: &Value, scope: Scope) -> Vec<Memory> {
    specs
        .as_array()
        .expect("specs")
        .iter()
        .map(|s| memory(s, scope))
        .collect()
}

const TODAY: &str = "2026-12-18";

#[test]
fn recorded_lines_and_parent_claims_match_python() {
    for case in list("parent_claims") {
        let folders: Vec<Vec<Memory>> = case["folders"]
            .as_array()
            .expect("list")
            .iter()
            .map(|f| memories(f, Scope::Project))
            .collect();
        assert_eq!(parent_claims(&folders, TODAY), strings(&case["claims"]));
    }
    for case in list("recorded") {
        let folders: Vec<Vec<Memory>> = case["folders"]
            .as_array()
            .expect("list")
            .iter()
            .map(|f| memories(f, Scope::Project))
            .collect();
        let parents = parent_claims(&folders, TODAY);
        let got = recorded_lines(
            &memories(&case["project"], Scope::Project),
            &memories(&case["global"], Scope::Global),
            &parents,
            TODAY,
            case["lapsed_project"].as_i64().expect("days"),
            case["lapsed_global"].as_i64().expect("days"),
        );
        assert_eq!(got.lines, strings(&case["lines"]));
        assert_eq!(got.handles, pairs(&case["handles"]));
    }
    for case in list("listed") {
        assert_eq!(listed(&strings(&case["lines"])), strings(&case["listed"]));
    }
}

#[test]
fn rules_text_reads_the_instruction_files_as_python_does() {
    for case in list("rules") {
        let root = tempfile::tempdir().expect("a temp folder");
        for folder in ["proj", "cfg"] {
            std::fs::create_dir(root.path().join(folder)).expect("a folder");
        }
        for (rel, data) in case["files"].as_object().expect("files") {
            let data = match data {
                Value::Array(rep) => bytes_of(&rep[0])
                    .repeat(usize::try_from(rep[1].as_u64().expect("n")).expect("fits")),
                one => bytes_of(one),
            };
            match rel.strip_suffix('/') {
                Some(folder) => {
                    std::fs::create_dir_all(root.path().join(folder)).expect("a folder");
                }
                None => std::fs::write(root.path().join(rel), data).expect("a file"),
            }
        }
        let (got, cut) = rules_text(&root.path().join("proj"), Some(&root.path().join("cfg")));
        assert_eq!(got, text(&case["text"]), "rules {}", case["name"]);
        assert_eq!(
            cut,
            case["cut"].as_bool().expect("cut"),
            "cut {}",
            case["name"]
        );
    }
}

#[test]
fn the_brief_and_the_session_arguments_match_python() {
    let session = &cases()["session"];
    assert_eq!(BRIEF, text(&session["brief"]));
    #[cfg(unix)]
    {
        use mem_core::capture::prompt::session_cmd;
        let argv = session_cmd(
            "claude",
            std::path::Path::new(text(&session["work"])),
            std::path::Path::new(text(&session["settings"])),
            text(&session["model"]),
            session["budget"].as_f64().expect("budget"),
        );
        assert_eq!(argv, strings(&session["argv"]));
    }
}

fn item_of(v: &Value) -> Kept {
    let get = |k: &str| text(&v[k]).to_owned();
    Kept {
        kind: get("kind"),
        signal: get("signal"),
        reach: get("reach"),
        weight: get("weight"),
        form: get("form"),
        claim: get("claim"),
        context: get("context"),
        evidence: get("evidence"),
        same_as: v["same_as"].as_str().map(str::to_owned),
    }
}

#[test]
fn mem_command_lines_and_answers_match_python() {
    let mem = ["MEM".to_owned(), "--flag".to_owned()];
    for case in list("commands") {
        let item = item_of(&case["item"]);
        let session = text(&case["session"]);
        let day = case["day"].as_str();
        assert_eq!(seen_on(day), strings(&case["seen_on"]));
        if case.get("confirm").is_some() {
            assert_eq!(
                confirm_cmd(&mem, &item, session, day),
                strings(&case["confirm"])
            );
        }
        if case.get("remember").is_some() {
            let (cmd, body) = remember_cmd(&mem, &item, session, day);
            assert_eq!(cmd, strings(&case["remember"]));
            assert_eq!(body, text(&case["body"]));
        }
    }
    for case in list("mem_results") {
        let code = i32::try_from(case["code"].as_i64().expect("code")).expect("fits");
        let Applied {
            outcome,
            handle,
            reason,
        } = mem_result(&item_of(&case["item"]), code, text(&case["stdout"]));
        let want = &case["result"];
        assert_eq!(
            json!([outcome, handle, reason]),
            *want,
            "code {code} stdout {:?}",
            case["stdout"]
        );
    }
    for case in list("failed") {
        let code = i32::try_from(case["code"].as_i64().expect("code")).expect("fits");
        assert_eq!(failed_reason(code), text(&case["reason"]));
    }
}
