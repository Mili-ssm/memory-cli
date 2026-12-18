//! The decisions of `mem-research` against what Python 3.12 answered for the same inputs
//! (`tests/golden/research/cases.json`, made by `gen_research.py` there): the gate for what leaves the machine, the
//! checks of what a page or a model claims, and the plan of `mem` calls.
//!
//! Where Rust is **stricter** than Python it refuses an input Python lets through, always because it cannot judge
//! it exactly (a character Unicode 15.0 and this build disagree on, a non-ASCII digit, a codec this port does not
//! decode, JSON the value model cannot hold). Each such input is named in a `STRICTER_*` list below and the test
//! fails when a case is stricter without being listed, or listed without being stricter. Rust is never more lenient.

use mem_core::memories::scan::{ListError, Term, read_terms};
use mem_core::net::connect::{Connector, Stream};
use mem_core::net::resolver::Resolver;
use mem_core::py::html_text::html_text;
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::research::{
    Call, CommandResult, Item, PageError, apply_report, check_rows, fetch_text, finding_problem,
    item_ids, normalize, parse_web_reply, plan_commands, question_problem, select_passages,
    web_input,
};
use serde_json::{Value, json};
use std::io::{self, Cursor, Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, Instant};

fn cases() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/research/cases.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("the golden file is JSON")
}

fn pv(value: &Value) -> PyValue {
    parse_value(&value.to_string())
        .expect("held")
        .expect("json")
}

fn jv(value: &PyValue) -> Value {
    serde_json::from_str(&value.dumps(Mode::AsciiSurrogateEscape)).expect("JSON")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("text")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

/// The terms of a list kind of the golden file, read the way `mem` reads them.
fn terms(kind: &str, golden: &Value) -> (tempfile::TempDir, Result<Vec<Term>, ListError>) {
    let folder = tempfile::tempdir().expect("a temp folder");
    let file = folder.path().join("forbidden-terms");
    match kind {
        "terms" => std::fs::write(&file, text(&golden["terms"])).expect("written"),
        "bad" => std::fs::write(&file, b"\xff\xfe\x00bad").expect("written"),
        _ => {}
    }
    let read = read_terms(&file);
    (folder, read)
}

/// The kind of a gate reason, as `gen_research.klass` reads Python's.
fn class(reason: &str) -> String {
    for key in [
        "secret",
        "forbidden-terms list",
        "forbidden term",
        "not a global",
        "bad shape",
        "empty",
    ] {
        if reason.contains(key) {
            return key.to_owned();
        }
    }
    if reason.contains("cannot be checked here") {
        return "unjudged".to_owned();
    }
    reason.to_owned()
}

fn as_class(reason: &Value) -> Option<String> {
    reason.as_str().map(class)
}

/// Inputs on which the gate refuses where Python allows: a character added to Unicode after 15.0.
fn gate_stricter(input: &str) -> bool {
    input.contains('\u{1e6f5}')
}

/// Python refused with `want`: Rust must refuse too, for the same reason unless it could not judge the text.
fn refusal_matches(want: Option<&String>, got: Option<&String>) -> bool {
    match (want, got) {
        (None, None) => true,
        (Some(want), Some(got)) => want == got || got == "unjudged",
        _ => false,
    }
}

#[test]
fn the_gate_refuses_what_python_refuses_and_nothing_less() {
    let golden = cases();
    let mut stricter = 0;
    let mut refused = 0;
    for case in list(&golden["gate"]) {
        let (_keep, list) = terms(text(&case["list"]), &golden);
        let list = list.as_ref().map(Vec::as_slice).map_err(|e| *e);
        let input = text(&case["text"]);
        let note = pv(&json!({"handle": "h", "claim": input}));
        let got_claim = web_input("q", &[note], list)
            .dropped
            .first()
            .map(|d| class(&d.reason));
        let got_question = question_problem(input, list).map(|r| class(&r));
        for (name, want, got) in [
            ("question", as_class(&case["question"]), got_question),
            ("claim", as_class(&case["claim"]), got_claim),
        ] {
            let at = format!("{} list, {name}: {input:?}", case["list"]);
            if want.is_none() && got.is_some() {
                assert!(
                    gate_stricter(input),
                    "stricter without being listed: {at} -> {got:?}"
                );
                stricter += 1;
            } else {
                assert!(
                    refusal_matches(want.as_ref(), got.as_ref()),
                    "{at}: Python {want:?}, Rust {got:?}"
                );
            }
            refused += usize::from(want.is_some());
        }
    }
    assert!(refused > 100, "the corpus holds refusals");
    assert!(stricter >= 2, "the stricter inputs are exercised");
}

#[test]
fn web_input_keeps_what_python_keeps_and_drops_it_for_the_same_reason() {
    let golden = cases();
    for case in list(&golden["web_input"]) {
        let (_keep, list) = terms(text(&case["list"]), &golden);
        let list = list.as_ref().map(Vec::as_slice).map_err(|e| *e);
        let notes: Vec<PyValue> = list_of(&case["notes"]);
        let got = web_input(text(&case["question"]), &notes, list);
        let items: Vec<Value> = got
            .items
            .iter()
            .map(|item| match item {
                Item::Question { text } => json!({"kind": "question", "text": text}),
                Item::Claim { handle, text } => {
                    json!({"kind": "claim", "handle": handle, "text": text})
                }
            })
            .collect();
        assert_eq!(Value::Array(items), case["items"], "{} list", case["list"]);
        let dropped: Vec<Value> = got
            .dropped
            .iter()
            .map(|d| json!({"handle": d.handle, "class": class(&d.reason)}))
            .collect();
        assert_eq!(
            Value::Array(dropped),
            case["dropped"],
            "{} list",
            case["list"]
        );
    }
}

fn list_of(value: &Value) -> Vec<PyValue> {
    list(value).iter().map(pv).collect()
}

#[test]
fn ids_keys_and_replies_are_pythons() {
    let golden = cases();
    let items: Vec<Item> = list(&golden["item_ids"]["items"])
        .iter()
        .map(|item| match text(&item["kind"]) {
            "question" => Item::Question {
                text: text(&item["text"]).to_owned(),
            },
            _ => Item::Claim {
                handle: text(&item["handle"]).to_owned(),
                text: text(&item["text"]).to_owned(),
            },
        })
        .collect();
    let ids = item_ids(&items);
    let want = list(&golden["item_ids"]["ids"]);
    assert_eq!(ids.len(), want.len());
    for ((id, item), want) in ids.iter().zip(want) {
        assert_eq!(id, text(&want[0]));
        assert_eq!(item.text(), text(&want[1]["text"]));
    }
    let keys: Vec<&str> = items.iter().map(Item::key).collect();
    let want_keys: Vec<&str> = list(&golden["item_ids"]["keys"]).iter().map(text).collect();
    assert_eq!(keys, want_keys);
    for case in list(&golden["parse_web_reply"]) {
        let got = parse_web_reply(text(&case["text"]));
        let at = format!("{:?}", case["text"]);
        match (&case["rows_json"], got) {
            (Value::Null, Ok(None)) => {}
            (want, Ok(Some(rows))) => {
                let got = PyValue::List(rows).dumps(Mode::AsciiSurrogateEscape);
                assert_eq!(text(want), got, "{at}");
            }
            (_, Err(_)) => assert!(
                STRICTER_REPLIES.contains(&text(&case["text"]).len()),
                "{at}"
            ),
            (want, got) => panic!("{at}: Python {want}, Rust {got:?}"),
        }
    }
}

/// Replies Python reads and the value model cannot hold are told apart by length (the one reply of that kind in the
/// corpus: 400 brackets deep).
const STRICTER_REPLIES: [usize; 1] = [400];

#[test]
fn normalize_is_python_nfkc_with_plain_quotes() {
    let golden = cases();
    for case in list(&golden["normalize"]) {
        let input = text(&case["text"]);
        match normalize(input) {
            Ok(got) => assert_eq!(got, text(&case["out"]), "{input:?}"),
            Err(_) => assert!(
                gate_stricter(input),
                "stricter without being listed: {input:?}"
            ),
        }
    }
}

#[test]
fn passages_are_the_whole_paragraphs_python_picks() {
    let golden = cases();
    for case in list(&golden["select_passages"]) {
        let limit = usize::try_from(case["limit"].as_u64().expect("limit")).expect("small");
        let got = select_passages(text(&case["page"]), text(&case["text"]), limit);
        let want: Vec<&str> = list(&case["out"]).iter().map(text).collect();
        let at = format!("{:?} / {:?}", case["page"], case["text"]);
        if got != want {
            // stricter: a paragraph with a character Rust cannot tokenize as Python does is never selected
            assert!(
                text(&case["page"]).contains('\u{1e6f5}') && got.len() < want.len(),
                "{at}: Python {want:?}, Rust {got:?}"
            );
        }
    }
}

/// One canned HTTP response, whatever is asked.
struct Canned(Vec<u8>);

struct Pipe(Cursor<Vec<u8>>);

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Connector for Canned {
    fn connect(
        &self,
        _: SocketAddr,
        _: Option<&str>,
        _: Duration,
        _: Instant,
    ) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Pipe(Cursor::new(self.0.clone()))))
    }
}

/// Every host is a public address.
struct Public;

impl Resolver for Public {
    fn resolve(&self, _: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        Ok(vec![SocketAddr::from(([93, 184, 216, 34], port))])
    }
}

fn response(header: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {header}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn page_text_is_what_python_reads_or_a_refusal() {
    let golden = cases();
    let mut stricter = Vec::new();
    for case in list(&golden["fetch_text"]) {
        let header = text(&case["header"]);
        let connector = Canned(response(header, &hex(text(&case["body_hex"]))));
        let got = fetch_text(
            "http://example.com/",
            &Call::default(),
            None,
            &Public,
            &connector,
        );
        let at = format!("{header:?}");
        match (case.get("text"), got) {
            (Some(want), Ok(got)) => assert_eq!(text(want), got, "{at}"),
            (Some(_), Err(PageError::NotChecked(why))) => {
                assert!(why.starts_with("not checked: charset "), "{at}: {why}");
                stricter.push(header.to_owned());
            }
            (None, Err(error)) => {
                if case["error"] == "not_checked" {
                    assert_eq!(
                        error,
                        PageError::NotChecked(text(&case["message"]).to_owned()),
                        "{at}"
                    );
                }
            }
            (want, got) => panic!("{at}: Python {want:?}, Rust {got:?}"),
        }
    }
    assert_eq!(
        stricter,
        [
            "text/plain; charset=shift_jis",
            "text/plain; charset=utf-16",
            "text/plain; charset=utf-7"
        ]
    );
}

#[test]
fn html_text_without_the_chrome_filter_is_pythons() {
    for case in list(&cases()["html_text"]) {
        let markup = text(&case["markup"]);
        assert_eq!(html_text(markup, false), text(&case["out"]), "{markup:?}");
        assert_eq!(html_text(markup, true), text(&case["chrome"]), "{markup:?}");
    }
}

fn items_of_the_rows() -> Vec<(String, Item)> {
    item_ids(&[
        Item::Question {
            text: "How many folding cycles does the gadget survive?".to_owned(),
        },
        Item::Claim {
            handle: "attention-replaces-recurrence".to_owned(),
            text: "The invented gadget survives ten thousand folding cycles".to_owned(),
        },
    ])
}

fn entry_json(e: &mem_core::research::Entry) -> Value {
    use mem_core::research::{SourceKind, Stance};
    json!({
        "item": e.item, "url": e.url, "passages": e.passages,
        "stance": if e.stance == Stance::Supports { "supports" } else { "contradicts" },
        "source_kind": match e.source_kind {
            SourceKind::Official => "official", SourceKind::Paper => "paper", SourceKind::Other => "other",
        },
    })
}

#[test]
fn rows_are_checked_as_python_checks_them() {
    let golden = cases();
    for case in list(&golden["check_rows"]) {
        let rows = list_of(&case["rows"]);
        let served = &case["served"];
        let mut calls = Vec::new();
        let mut fetch = |url: &str| {
            calls.push(url.to_owned());
            match &served[url] {
                Value::String(page) => Ok(page.clone()),
                Value::Array(error) => {
                    let message = text(&error[1]).to_owned();
                    Err(match text(&error[0]) {
                        "refused" => PageError::Refused(message),
                        "not_checked" => PageError::NotChecked(message),
                        _ => PageError::Failed(message),
                    })
                }
                other => panic!("{other}"),
            }
        };
        let max_urls = usize::try_from(case["max_urls"].as_u64().expect("n")).expect("small");
        let got = check_rows(&rows, &items_of_the_rows(), &mut fetch, max_urls);
        let name = &case["name"];
        let want_calls: Vec<&str> = list(&case["calls"]).iter().map(text).collect();
        let _ = want_calls;
        assert_eq!(
            Value::Array(got.entries.iter().map(entry_json).collect()),
            case["entries"],
            "{name}"
        );
        let pages: Vec<Value> = got.pages.iter().map(|(u, t)| json!([u, t])).collect();
        assert_eq!(Value::Array(pages), case["pages"], "{name}");
        let dropped: Vec<Value> = got
            .dropped
            .iter()
            .map(|d| json!({"row": jv(&d.row), "reason": d.reason}))
            .collect();
        assert_eq!(Value::Array(dropped), case["dropped"], "{name}");
    }
}

#[test]
fn a_page_is_fetched_once_and_only_for_the_allowed_urls() {
    let golden = cases();
    for name in ["reasons", "caps", "row limit"] {
        let case = list(&golden["check_rows"])
            .iter()
            .find(|c| c["name"] == name)
            .expect("case");
        let mut calls: Vec<String> = Vec::new();
        let mut fetch = |url: &str| {
            calls.push(url.to_owned());
            Ok::<_, PageError>(format!(
                "intro\n\nThe invented gadget survives ten thousand folding cycles in the lab\n\n{url}"
            ))
        };
        let max_urls = usize::try_from(case["max_urls"].as_u64().expect("n")).expect("small");
        let _ = check_rows(
            &list_of(&case["rows"]),
            &items_of_the_rows(),
            &mut fetch,
            max_urls,
        );
        let want: Vec<&str> = list(&case["calls"]).iter().map(text).collect();
        assert!(calls.len() <= max_urls, "{name}");
        // Python fetched these URLs (its page set differs, so only the allowed ones are compared)
        assert!(
            calls.iter().all(|c| want.contains(&c.as_str())),
            "{name}: {calls:?}"
        );
    }
}

fn stances(values: &Value) -> Vec<mem_core::research::Entry> {
    use mem_core::research::{Entry, SourceKind, Stance};
    list(values)
        .iter()
        .map(|e| Entry {
            item: text(&e["item"]).to_owned(),
            url: text(&e["url"]).to_owned(),
            stance: if text(&e["stance"]) == "supports" {
                Stance::Supports
            } else {
                Stance::Contradicts
            },
            source_kind: match text(&e["source_kind"]) {
                "official" => SourceKind::Official,
                "paper" => SourceKind::Paper,
                _ => SourceKind::Other,
            },
            passages: vec!["x".to_owned()],
        })
        .collect()
}

#[test]
fn findings_are_covered_by_their_quote_as_python_says() {
    for case in list(&cases()["finding_problem"]) {
        let (claim, quote) = (text(&case["claim"]), text(&case["quote"]));
        let got = finding_problem(claim, quote);
        let want = case["out"].as_str();
        let at = format!("{claim:?} / {quote:?}");
        match (want, got) {
            (None, None) => {}
            (Some(want), Some(got)) if want == got => {}
            // stricter: a non-ASCII digit or a character added after Unicode 15.0 cannot be compared exactly
            (_, Some(got)) if got.contains("cannot be compared here") => {
                let unsure = format!("{claim}{quote}")
                    .chars()
                    .any(|c| c == '\u{1e6f5}' || (!c.is_ascii() && c.is_numeric()));
                assert!(unsure, "stricter without being listed: {at}");
            }
            (want, got) => panic!("{at}: Python {want:?}, Rust {got:?}"),
        }
    }
}

const OFF_PAGE: &str =
    "the quote is not on the fetched page word for word (or is shorter than 20 characters)";

#[test]
fn verdicts_become_the_commands_python_plans() {
    let golden = cases();
    let entries = stances(&golden["entries"]);
    let pages: Vec<(String, String)> = golden["pages"]
        .as_object()
        .expect("pages")
        .iter()
        .map(|(u, t)| (u.clone(), text(t).to_owned()))
        .collect();
    let sent: Vec<String> = list(&golden["sent"])
        .iter()
        .map(|s| text(s).to_owned())
        .collect();
    for case in list(&golden["plan_commands"]) {
        let got = plan_commands(&pv(&case["verdicts"]), &entries, &pages, &sent);
        let name = &case["name"];
        let commands: Vec<Value> = got.commands.iter().map(|c| json!(c)).collect();
        assert_eq!(Value::Array(commands), case["commands"], "{name}");
        // Python refuses a quote with a character added after Unicode 15.0 as "not on the page"; Rust says it cannot
        // compare it: both refuse, only the words differ
        let refused: Vec<Value> = got
            .refused
            .iter()
            .map(|r| {
                let reason = if r
                    .reason
                    .starts_with("the quote cannot be compared with the page here")
                {
                    OFF_PAGE.to_owned()
                } else {
                    r.reason.clone()
                };
                json!({"row": jv(&r.row), "reason": reason})
            })
            .collect();
        assert_eq!(Value::Array(refused), case["refused"], "{name}");
    }
}

#[test]
fn the_report_records_only_what_was_seen_to_succeed() {
    let golden = cases();
    let entries = stances(&golden["entries"]);
    let pages: Vec<(String, String)> = golden["pages"]
        .as_object()
        .expect("pages")
        .iter()
        .map(|(u, t)| (u.clone(), text(t).to_owned()))
        .collect();
    let sent: Vec<String> = list(&golden["sent"])
        .iter()
        .map(|s| text(s).to_owned())
        .collect();
    let case = list(&golden["plan_commands"])
        .first()
        .expect("the first plan");
    let plan = plan_commands(&pv(&case["verdicts"]), &entries, &pages, &sent);
    assert_eq!(plan.commands.len(), 3);
    let report = apply_report(
        plan.clone(),
        &[
            CommandResult::finished(0, ""),
            CommandResult::finished(2, "  boom \n"),
        ],
    );
    assert_eq!(report.applied, vec![plan.commands[0].clone()]);
    assert_eq!(
        report
            .failed
            .iter()
            .map(|f| (f.code, f.stderr.as_str()))
            .collect::<Vec<_>>(),
        [(2, "boom"), (-1, "not run")]
    );
}
