//! The decisions of `mem-research` against what Python 3.12 answered for the same inputs
//! (`tests/golden/research/cases.json`, made by `gen_research.py` there): the gate for what leaves the machine, the
//! checks of what a page or a model claims, and the plan of `mem` calls.
//!
//! Where Rust is **stricter** than Python it refuses an input Python lets through, always because it cannot judge
//! it exactly (a character Unicode 15.0 and this build disagree on, a non-ASCII digit, a codec this port does not
//! decode, JSON the value model cannot hold). Each such input is named in a `STRICTER_*` list below and the test
//! fails when a case is stricter without being listed, or listed without being stricter. Rust is never more lenient.

use mem_core::config::Env;
use mem_core::net::connect::{Connector, Stream};
use mem_core::net::resolver::Resolver;
use mem_core::py::html_text::html_text;
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::research::{
    Call, Checked, Chosen, Item, ListState, Note, Origin, PageError, Scope, Terms, WebInput,
    WebReply, fetch_text, finding_problem, item_ids, load_terms, normalize, parse_web_reply,
    plan_commands, question_problem, select_passages, web_input,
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

/// The terms of a list kind of the golden file, loaded the way `mem` loads them.
fn terms(kind: &str, golden: &Value) -> (tempfile::TempDir, Terms) {
    let folder = tempfile::tempdir().expect("a temp folder");
    let config = folder.path().join("agent-memory");
    std::fs::create_dir(&config).expect("a config folder");
    let file = config.join("forbidden-terms");
    match kind {
        "terms" => std::fs::write(&file, text(&golden["terms"])).expect("written"),
        "bad" => std::fs::write(&file, b"\xff\xfe\x00bad").expect("written"),
        _ => {}
    }
    let base = folder.path().to_str().expect("a UTF-8 path");
    let loaded = load_terms(&Env::from_pairs([("XDG_CONFIG_HOME", base)]));
    let want = match kind {
        "none" => ListState::NoList,
        "bad" => ListState::Unreadable,
        _ => ListState::Readable,
    };
    assert_eq!(loaded.state(), want, "{kind}");
    (folder, loaded)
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

/// Inputs on which the gate refuses where Python allows, because of a character added to Unicode after 15.0.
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

/// The corpus texts the egress gate refuses and Python lets through (list `terms`), with the class of the reason:
/// a term with an invisible character, a space or a line feed inside (rule 2), a Cyrillic look-alike letter in a Latin
/// word, and a soft term of another kind (`widget`, of kind `finding`) that counts here because nobody can approve it.
/// Every other refusal of Python is kept, with its own reason.
const NEWLY_REFUSED: [(&str, &str); 7] = [
    ("A widget for findings", "forbidden term"),
    ("What does Zor bco ship?", "forbidden term"),
    ("What does Zorb\u{441}o ship?", "forbidden term"),
    ("What does Zor\u{200b}bco ship?", "forbidden term"),
    ("What does Zor\u{ad}bco ship?", "forbidden term"),
    ("Z o r b c o", "forbidden term"),
    ("Zor\nbco", "forbidden term"),
];

#[test]
fn the_gate_refuses_what_python_refuses_and_nothing_less() {
    let golden = cases();
    let mut newly = Vec::new();
    let mut refused = 0;
    // a question is cleared against a list with no terms; `web_input` then checks the claims against the list at hand
    let (_empty, no_list) = terms("none", &golden);
    let q = question_problem("q", &no_list).expect("cleared").text;
    for case in list(&golden["gate"]) {
        let (_keep, terms) = terms(text(&case["list"]), &golden);
        let input = text(&case["text"]);
        let offered = Note {
            handle: "h".to_owned(),
            claim: input.to_owned(),
            scope: Scope::Global,
            origin: Origin::Other,
            chosen: Chosen::ByMemoryStep,
        };
        let got_claim = web_input(&q, &[offered], &terms)
            .dropped
            .first()
            .map(|d| class(&d.reason));
        let got_question = question_problem(input, &terms).err().map(|r| class(&r));
        for (name, want, got) in [
            ("question", as_class(&case["question"]), got_question),
            ("claim", as_class(&case["claim"]), got_claim),
        ] {
            let at = format!("{} list, {name}: {input:?}", case["list"]);
            if want.is_none() && got.is_some() {
                if !gate_stricter(input) {
                    let kind = if got.as_deref() == Some("forbidden term") {
                        "forbidden term"
                    } else {
                        "mixed"
                    };
                    newly.push((text(&case["list"]).to_owned(), input.to_owned(), kind));
                }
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
    newly.sort();
    newly.dedup();
    let want: Vec<(String, String, &str)> = NEWLY_REFUSED
        .iter()
        .map(|(input, kind)| ("terms".to_owned(), (*input).to_owned(), *kind))
        .collect();
    let mut want = want;
    want.sort();
    assert_eq!(newly, want);
}

/// The note of a golden case as the types hold it: Python's `get("scope", "global")` made explicit. A value that is no
/// note with text for handle and claim is `Err(label)`: the type cannot hold it, Python drops it as `bad shape`.
fn note(value: &Value) -> Result<Note, String> {
    let label = value.get("handle").and_then(Value::as_str).unwrap_or("?");
    let (Some(handle), Some(claim)) = (
        value.get("handle").and_then(Value::as_str),
        value.get("claim").and_then(Value::as_str),
    ) else {
        return Err(label.to_owned());
    };
    let scope = match value.get("scope") {
        None => Scope::Global,
        Some(scope) => scope.as_str().map_or(Scope::NotGlobal, Scope::parse),
    };
    Ok(Note {
        handle: handle.to_owned(),
        claim: claim.to_owned(),
        scope,
        origin: Origin::Other,
        chosen: Chosen::ByMemoryStep,
    })
}

#[test]
fn web_input_keeps_what_python_keeps_and_drops_it_for_the_same_reason() {
    let golden = cases();
    let (_empty, no_list) = terms("none", &golden);
    let q = question_problem(text(&golden["web_input"][0]["question"]), &no_list)
        .expect("cleared")
        .text;
    for case in list(&golden["web_input"]) {
        let (_keep, terms) = terms(text(&case["list"]), &golden);
        let (mut items, mut dropped): (Vec<Value>, Vec<Value>) = (
            vec![json!({"kind": "question", "text": q.as_str()})],
            vec![],
        );
        // one note at a time keeps Python's order of the dropped, with what the types cannot hold in its place
        for value in list(&case["notes"]) {
            let Ok(offered) = note(value) else {
                let label = value.get("handle").and_then(Value::as_str).unwrap_or("?");
                dropped.push(json!({"handle": label, "class": "bad shape"}));
                continue;
            };
            let got = web_input(&q, &[offered], &terms);
            for item in &got.items[1..] {
                if let Item::Claim { handle, text } = item {
                    items.push(json!({"kind": "claim", "handle": handle, "text": text.as_str()}));
                }
            }
            for d in &got.dropped {
                dropped.push(json!({"handle": d.handle, "class": class(&d.reason)}));
            }
        }
        let (mut want_items, mut want_dropped) = (
            list(&case["items"]).to_vec(),
            list(&case["dropped"]).to_vec(),
        );
        if text(&case["list"]) == "terms" {
            // stricter: the soft term `Widget` is of kind `finding`, which counts for the web
            want_items.retain(|item| item["handle"] != "l");
            want_dropped.push(json!({"handle": "l", "class": "forbidden term"}));
        }
        assert_eq!(items, want_items, "{} list", case["list"]);
        assert_eq!(dropped, want_dropped, "{} list", case["list"]);
    }
}

#[test]
fn ids_keys_and_replies_are_pythons() {
    let golden = cases();
    // the items the gate makes of the corpus texts (the claims of the corpus are clean)
    let (_empty, no_list) = terms("none", &golden);
    let kinds = list(&golden["item_ids"]["items"]);
    let mut items: Vec<Item> = Vec::new();
    for item in kinds {
        let said = text(&item["text"]);
        let cleared = question_problem(said, &no_list).expect("cleared").text;
        if text(&item["kind"]) == "question" {
            items.push(Item::Question { text: cleared });
        } else {
            let offered = Note {
                handle: text(&item["handle"]).to_owned(),
                claim: said.to_owned(),
                scope: Scope::Global,
                origin: Origin::Other,
                chosen: Chosen::ByMemoryStep,
            };
            let got = web_input(&cleared, &[offered], &no_list);
            assert!(got.dropped.is_empty(), "{said:?}");
            items.push(got.items[1].clone());
        }
    }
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
            (Value::Null, WebReply::NoRows) => {}
            (want, WebReply::Rows(rows)) => {
                let got = PyValue::List(rows).dumps(Mode::AsciiSurrogateEscape);
                assert_eq!(text(want), got, "{at}");
            }
            (_, WebReply::Unreadable(_)) => assert!(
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
        let call = Call::from_env(&Env::from_pairs([("MEM_SANDBOX", "0")]), &[]);
        let got = fetch_text(
            "http://example.com/",
            &call,
            Instant::now() + Duration::from_secs(60),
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

/// What the web step was sent: a claim for each handle of `sent`, through the real gate.
fn web_of(sent: &[String]) -> WebInput {
    let (_empty, none) = terms("none", &cases());
    let q = question_problem("q", &none).expect("cleared").text;
    let notes: Vec<Note> = sent
        .iter()
        .map(|handle| Note {
            handle: handle.clone(),
            claim: format!("a claim about {handle}"),
            scope: Scope::Global,
            origin: Origin::Other,
            chosen: Chosen::ByMemoryStep,
        })
        .collect();
    let web = web_input(&q, &notes, &none);
    assert_eq!(web.dropped.len(), 0);
    web
}

/// The golden file's entries and pages as the page check returns them.
fn checked_of(golden: &Value) -> Checked {
    Checked {
        entries: stances(&golden["entries"]),
        pages: golden["pages"]
            .as_object()
            .expect("pages")
            .iter()
            .map(|(u, t)| (u.clone(), text(t).to_owned()))
            .collect(),
        dropped: Vec::new(),
    }
}

const OFF_PAGE: &str =
    "the quote is not on the fetched page word for word (or is shorter than 20 characters)";

/// The plan rows Rust refuses and Python plans, as (case, the row's verdict or `finding`, the note or claim, the
/// reason): the stored text is checked harder here (a fact against its quote, a dispute needs two hosts). Every other
/// refusal of Python stays, with its own reason.
const NEWLY_NOT_PLANNED: &[(&str, &str, &str, &str)] = &[
    (
        "each verdict",
        "confirmed",
        "attention-replaces-recurrence",
        FACT_OVER_QUOTE,
    ),
    (
        "each verdict",
        "contradicted",
        "attention-replaces-recurrence",
        FACT_OVER_QUOTE,
    ),
    (
        "note refusals",
        "confirmed",
        "attention-replaces-recurrence",
        FACT_OVER_QUOTE,
    ),
    (
        "note refusals",
        "confirmed",
        "attention-replaces-recurrence",
        FACT_OVER_QUOTE,
    ),
    (
        "dup keys",
        "confirmed",
        "attention-replaces-recurrence",
        FACT_OVER_QUOTE,
    ),
];

/// The reason of a fact that says more than its quote.
const FACT_OVER_QUOTE: &str =
    "the fact: the claim says more than its quote (under 70% of its content words are in it)";

fn row_label(row: &Value) -> (String, String) {
    let verdict = row["verdict"].as_str().unwrap_or("finding").to_owned();
    let who = row["note"]
        .as_str()
        .or(row["claim"].as_str())
        .unwrap_or("?");
    (verdict, who.to_owned())
}

#[test]
fn verdicts_become_the_commands_python_plans() {
    let golden = cases();
    let checked = checked_of(&golden);
    let sent: Vec<String> = list(&golden["sent"])
        .iter()
        .map(|s| text(s).to_owned())
        .collect();
    let web = web_of(&sent);
    let mut newly = Vec::new();
    for case in list(&golden["plan_commands"]) {
        let got = plan_commands(&pv(&case["verdicts"]), &checked, &web);
        let name = text(&case["name"]);
        // never more lenient: every command is one Python plans, in the same order
        let want: Vec<&Value> = list(&case["commands"]).iter().collect();
        let commands: Vec<Value> = got.commands.iter().map(|c| json!(c.args())).collect();
        let mut at = 0;
        for command in &commands {
            at += want[at..]
                .iter()
                .position(|w| *w == command)
                .unwrap_or_else(|| panic!("{name}: Rust plans {command}, Python does not"))
                + 1;
        }
        // Python refused with `want`: Rust refuses the same rows for the same reason, and refuses more rows only
        // for a reason of the stricter checks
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
        let python: Vec<&Value> = list(&case["refused"]).iter().collect();
        for kept in &python {
            assert!(refused.contains(kept), "{name}: Python refuses {kept}");
        }
        for extra in refused.iter().filter(|r| !python.contains(r)) {
            let (verdict, who) = row_label(&extra["row"]);
            newly.push((
                name.to_owned(),
                verdict,
                who,
                extra["reason"].as_str().expect("reason").to_owned(),
            ));
        }
        assert_eq!(
            want.len() - commands.len(),
            refused.len() - python.len(),
            "{name}: a command that is gone has a new refusal"
        );
    }
    let pinned: Vec<(String, String, String, String)> = NEWLY_NOT_PLANNED
        .iter()
        .map(|(a, b, c, d)| {
            (
                (*a).to_owned(),
                (*b).to_owned(),
                (*c).to_owned(),
                (*d).to_owned(),
            )
        })
        .collect();
    assert_eq!(newly, pinned);
}
