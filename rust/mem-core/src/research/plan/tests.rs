//! The plan of `mem` calls against hostile verdicts: what may be stored, how much, and when a dispute stands.

use super::*;
use crate::config::Env;
use crate::py::json::value::parse_value;
use crate::research::gate::{Chosen, Note, Origin, Scope, load_terms, question_problem, web_input};
use serde_json::{Value, json};

const QUOTE: &str = "The invented gadget survives ten thousand folding cycles in the lab";
const FACT: &str = "The gadget survives ten thousand folding cycles in the lab";

/// The web input of a run that sent the note `h1`.
fn web() -> WebInput {
    let terms = load_terms(&Env::from_pairs([("XDG_CONFIG_HOME", "/nonexistent/none")]));
    let question = question_problem("q", &terms).expect("cleared").text;
    let offered = Note {
        handle: "h1".to_owned(),
        claim: "a claim".to_owned(),
        scope: Scope::Global,
        origin: Origin::Other,
        chosen: Chosen::ByMemoryStep,
    };
    web_input(&question, &[offered], &terms)
}

fn entry(item: &str, url: &str, stance: Stance, kind: SourceKind) -> Entry {
    Entry {
        item: item.to_owned(),
        url: url.to_owned(),
        stance,
        source_kind: kind,
        passages: vec!["x".to_owned()],
    }
}

/// Pages that all say `QUOTE`, and one entry of `h1` per URL with the stance and kind given.
fn checked(urls: &[(&str, Stance, SourceKind)]) -> Checked {
    checked_on(urls, QUOTE)
}

fn checked_on(urls: &[(&str, Stance, SourceKind)], quote: &str) -> Checked {
    Checked {
        entries: urls
            .iter()
            .map(|(url, stance, kind)| entry("h1", url, *stance, *kind))
            .collect(),
        pages: urls
            .iter()
            .map(|(url, ..)| ((*url).to_owned(), format!("Intro. {quote}. Outro.")))
            .collect(),
        dropped: Vec::new(),
    }
}

fn plan(verdicts: &Value, checked: &Checked) -> Plan {
    let parsed = parse_value(&verdicts.to_string()).unwrap().unwrap();
    plan_commands(&parsed, checked, &web())
}

fn note_row(verdict: &str, url: &str, fact: &str) -> Value {
    json!({"note": "h1", "verdict": verdict, "url": url, "fact": fact, "quote": QUOTE})
}

fn confirmed(url: &str) -> Checked {
    checked(&[(url, Stance::Supports, SourceKind::Other)])
}

fn reasons(plan: &Plan) -> Vec<&str> {
    plan.refused.iter().map(|r| r.reason.as_str()).collect()
}

#[test]
fn a_good_confirmation_is_planned_with_the_url_that_was_fetched_without_its_fragment() {
    let url = "https://a.example/p";
    let got = plan(
        &json!({"notes": [note_row("confirmed", url, FACT)]}),
        &confirmed(url),
    );
    assert_eq!(got.commands.len(), 1, "{:?}", got.refused);
    let args = got.commands[0].args();
    assert_eq!(args[..3], ["note", "confirm", "h1"]);
    assert_eq!(args[6], url);
}

#[test]
fn a_fragment_is_not_stored_and_white_space_or_length_in_a_url_refuses_the_row() {
    let with_fragment = "https://a.example/p#section";
    let got = plan(
        &json!({"notes": [note_row("confirmed", with_fragment, FACT)]}),
        &confirmed(with_fragment),
    );
    assert_eq!(got.commands[0].args()[6], "https://a.example/p");
    for bad in [
        "https://a.example/a b".to_owned(),
        "https://a.example/a\u{a0}b".to_owned(),
        format!("https://a.example/{}", "x".repeat(2048)),
    ] {
        let got = plan(
            &json!({"notes": [note_row("confirmed", &bad, FACT)]}),
            &confirmed(&bad),
        );
        assert_eq!(got.commands.len(), 0, "{bad:?}");
        assert_eq!(got.refused.len(), 1, "{bad:?}");
    }
}

#[test]
fn a_fact_with_a_control_bidirectional_or_invisible_character_is_refused() {
    let url = "https://a.example/p";
    for bad in ["\t", "\n", "\u{202e}", "\u{2066}", "\u{200b}", "\u{0}"] {
        let fact = format!("{FACT}{bad}");
        let got = plan(
            &json!({"notes": [note_row("confirmed", url, &fact)]}),
            &confirmed(url),
        );
        assert_eq!(got.commands.len(), 0, "{bad:?}");
        assert_eq!(
            reasons(&got),
            ["a value holds a control or invisible character"]
        );
    }
}

#[test]
fn a_claim_and_a_fact_are_at_most_500_characters() {
    let url = "https://a.example/p";
    let at = |n: usize| FACT.repeat(n / FACT.len() + 1)[..n].to_owned();
    let (fine, long) = (at(500), at(501));
    let fact_row = |fact: &str| json!({"notes": [note_row("confirmed", url, fact)]});
    assert_eq!(plan(&fact_row(&fine), &confirmed(url)).commands.len(), 1);
    let got = plan(&fact_row(&long), &confirmed(url));
    assert_eq!(reasons(&got), ["the fact is over 500 characters"]);
    let finding = |claim: &str| json!({"findings": [{"claim": claim, "url": url, "quote": QUOTE}]});
    assert_eq!(plan(&finding(&fine), &confirmed(url)).commands.len(), 1);
    let got = plan(&finding(&long), &confirmed(url));
    assert_eq!(reasons(&got), ["the claim is over 500 characters"]);
    let got = plan(
        &finding("The gadget\nsurvives ten thousand folding cycles in the lab"),
        &confirmed(url),
    );
    assert_eq!(
        reasons(&got),
        ["a value holds a control or invisible character"]
    );
}

#[test]
fn a_quote_is_at_most_1000_characters() {
    let url = "https://a.example/p";
    let quoted = |n: usize| {
        format!("{QUOTE}. {}", "padding words ".repeat(n))[..]
            .chars()
            .take(n)
            .collect::<String>()
    };
    // the page holds the whole quote either way: only its length differs
    for (quote, kept) in [(quoted(1000), true), (quoted(1001), false)] {
        let checked = checked_on(&[(url, Stance::Supports, SourceKind::Other)], &quote);
        let notes = json!({"notes": [{"note": "h1", "verdict": "confirmed", "url": url, "fact": FACT, "quote": quote}]});
        let findings = json!({"findings": [{"claim": FACT, "url": url, "quote": quote}]});
        for rows in [&notes, &findings] {
            let got = plan(rows, &checked);
            assert_eq!(
                got.commands.len(),
                usize::from(kept),
                "{}: {:?}",
                quote.chars().count(),
                got.refused
            );
            if !kept {
                assert_eq!(reasons(&got), ["the quote is over 1000 characters"]);
            }
        }
    }
}

#[test]
fn a_fact_that_says_more_than_its_quote_is_refused_like_a_finding_claim() {
    let url = "https://a.example/p";
    for fact in [
        "holds",
        "The gadget survives 20000 folding cycles in the lab",
    ] {
        let got = plan(
            &json!({"notes": [note_row("confirmed", url, fact)]}),
            &confirmed(url),
        );
        assert_eq!(got.commands.len(), 0, "{fact}");
        assert!(reasons(&got)[0].starts_with("the fact: "), "{fact}");
    }
}

const OFFICIAL: SourceKind = SourceKind::Official;
const DENIAL: &str = "The invented gadget does not survive ten thousand folding cycles in the lab";

/// Disputing rows with a quote that denies the claim, one per URL, each of an official source.
fn disputes(urls: &[&str]) -> (Value, Checked) {
    let rows: Vec<Value> = urls
        .iter()
        .map(|url| {
            json!({"note": "h1", "verdict": "contradicted", "url": url, "quote": DENIAL,
                "fact": "The gadget does not survive ten thousand folding cycles in the lab"})
        })
        .collect();
    let entries: Vec<_> = urls
        .iter()
        .map(|u| (*u, Stance::Contradicts, OFFICIAL))
        .collect();
    (json!({"notes": rows}), checked_on(&entries, DENIAL))
}

#[test]
fn a_dispute_needs_two_sources_on_two_different_hosts() {
    // one official source: reported, not applied
    let (verdicts, pages) = disputes(&["https://a.example/p"]);
    let got = plan(&verdicts, &pages);
    assert_eq!(got.commands.len(), 0);
    assert!(
        reasons(&got)[0]
            .starts_with("downgraded to no source: a dispute needs two accepted sources")
    );
    // two pages of the same site, `www.` or not, are one source
    for same in [
        ["https://a.example/p", "https://a.example/q"],
        ["https://a.example/p", "https://www.A.example:443/q"],
        ["https://a.example/p", "https://a.example./q"],
        ["https://docs.a.example/p", "https://api.a.example/q"],
    ] {
        let (verdicts, pages) = disputes(&same);
        let got = plan(&verdicts, &pages);
        assert_eq!(got.commands.len(), 0, "{same:?}");
        assert_eq!(got.refused.len(), 2, "{same:?}");
    }
    // two hosts: both rows are planned
    let (verdicts, pages) = disputes(&["https://a.example/p", "https://b.example/q"]);
    let got = plan(&verdicts, &pages);
    assert_eq!(got.commands.len(), 2, "{:?}", got.refused);
    assert_eq!(got.refused.len(), 0);
}

#[test]
fn a_dispute_with_a_second_row_that_is_refused_stands_alone_and_is_refused() {
    // the second row's quote is not on the page, so it is not an accepted row
    let (mut verdicts, pages) = disputes(&["https://a.example/p", "https://b.example/q"]);
    verdicts["notes"][1]["quote"] = json!("a quote that is nowhere on the page at all");
    let got = plan(&verdicts, &pages);
    assert_eq!(got.commands.len(), 0);
    assert_eq!(got.refused.len(), 2);
}

#[test]
fn at_most_twenty_different_commands_are_kept_and_the_rest_is_left_out() {
    let urls: Vec<String> = (0..25).map(|n| format!("https://s{n}.example/p")).collect();
    let entries: Vec<_> = urls
        .iter()
        .map(|u| (u.as_str(), Stance::Supports, SourceKind::Other))
        .collect();
    let mut rows: Vec<Value> = urls
        .iter()
        .map(|url| json!({"claim": FACT, "url": url, "quote": QUOTE}))
        .collect();
    rows.push(rows[0].clone());
    let got = plan(&json!({"findings": rows}), &checked(&entries));
    assert_eq!(got.commands.len(), MAX_COMMANDS);
    assert_eq!(
        got.left_out.len(),
        5,
        "the duplicate is removed, not left out"
    );
    assert_eq!(got.commands[0].args()[7], urls[0]);
    assert_eq!(got.left_out[0].args()[7], urls[20]);
}

#[test]
fn a_run_ended_by_a_signal_or_without_a_code_failed_and_each_command_gets_its_own_result() {
    let urls = [
        "https://a.example/p",
        "https://b.example/p",
        "https://c.example/p",
    ];
    let entries: Vec<_> = urls
        .iter()
        .map(|u| (*u, Stance::Supports, SourceKind::Other))
        .collect();
    let rows: Vec<Value> = urls
        .iter()
        .map(|url| json!({"claim": FACT, "url": url, "quote": QUOTE}))
        .collect();
    let got = plan(&json!({"findings": rows}), &checked(&entries));
    let mut answers = vec![
        CommandResult::finished(Some(0), ""),
        CommandResult::finished(Some(2), "  boom \n"),
        CommandResult::finished(None, " killed "),
    ]
    .into_iter();
    let (mut seen, first) = (Vec::new(), got.commands[0].clone());
    let report = got.run(|command| {
        seen.push(command.clone());
        answers.next().expect("an answer per command")
    });
    assert_eq!(seen.len(), 3, "every command is handed over in order");
    assert_eq!(report.applied, vec![first]);
    let failed: Vec<_> = report
        .failed
        .iter()
        .map(|f| (f.code, f.stderr.as_str()))
        .collect();
    assert_eq!(
        failed,
        [
            (2, "boom"),
            (-1, "Killed: ended without an exit code killed")
        ]
    );
}

// The golden file of Python's answers: a `Checked` is built from it here, because only this module can make one.

fn cases() -> Value {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/research/cases.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("the golden file is JSON")
}

fn pv(value: &Value) -> PyValue {
    parse_value(&value.to_string())
        .expect("held")
        .expect("json")
}

fn jv(value: &PyValue) -> Value {
    use crate::py::json::Mode;
    serde_json::from_str(&value.dumps(Mode::AsciiSurrogateEscape)).expect("JSON")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("text")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

fn stances(values: &Value) -> Vec<Entry> {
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

/// What the web step was sent: a claim for each handle of `sent`, through the real gate.
fn web_of(sent: &[String]) -> WebInput {
    let none = load_terms(&Env::from_pairs([("XDG_CONFIG_HOME", "/nonexistent/none")]));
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
