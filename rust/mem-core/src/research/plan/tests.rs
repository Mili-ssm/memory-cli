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
