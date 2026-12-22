//! The pure decisions of `mem-synthesize` against what Python 3.12 gave for a corpus of reports, answers and
//! syntheses (`tests/golden/synthesize/cases.json`, made by `generate.py` beside it): every ported function on
//! hostile text (CRLF, a lone CR, missing sections, repeated headings, code fences, non-ASCII headings, empty
//! files, very long lines).

use mem_core::synthesize::answer::parse_answer;
use mem_core::synthesize::backfill::{BackfillRow, backfill_row, backfill_table, proposals};
use mem_core::synthesize::done::{Done, parse_done};
use mem_core::synthesize::report::{
    NoteState, RefKind, Report, parse_report, ref_lines, scope_text,
};
use mem_core::synthesize::sections::{
    Number, changed_outside, load_error, parts_of, resolve_parts, split_parts,
};
use mem_core::synthesize::select::{Selected, input_notes, input_units, select};
use mem_core::synthesize::summary::{Session, summary};
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::topics::{
    TopicRow, attach_lines, count_parts, dry_run_line, new_row, part_of, reference_status, table,
    topics_without_synthesis,
};
use mem_core::synthesize::units_view::units_text;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::OnceLock;

fn cases() -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/synthesize/cases.json"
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

/// An integer as the golden holds it: past 63 bits it is `{"big": "<digits>"}`.
fn num(n: &Number) -> Value {
    n.as_str()
        .parse::<i64>()
        .map_or_else(|_| json!({"big": n.as_str()}), Value::from)
}

/// The number the golden holds.
fn number_of(v: &Value) -> Number {
    let digits = v["big"].as_str().map_or_else(
        || v.as_i64().expect("an integer").to_string(),
        str::to_owned,
    );
    Number::parse(&digits).expect("digits")
}

type Save = (String, String, Vec<(String, String)>);

fn strings(items: &[String]) -> Value {
    json!(items)
}

fn report_json(r: &Report) -> Value {
    let notes: serde_json::Map<String, Value> = r
        .notes
        .iter()
        .map(|(k, s)| {
            (
                k.clone(),
                json!(if *s == NoteState::Used {
                    "used"
                } else {
                    "unused"
                }),
            )
        })
        .collect();
    json!({
        "checked": num(&r.checked),
        "unsupported": num(&r.unsupported),
        "notes": notes,
        "claims": r.claims.iter().map(|c| json!({"part": c.part, "start": c.start, "kind": c.kind, "note": c.note, "fix": c.fix})).collect::<Vec<_>>(),
        "parts": strings(&r.parts),
        "refs": r.refs.iter().map(|x| json!({
            "part": x.part, "number": num(&x.number),
            "kind": if x.kind == RefKind::Missing { "missing" } else { "wrong" },
            "current": x.current, "target": x.target,
        })).collect::<Vec<_>>(),
        "ref_malformed": r.ref_malformed,
    })
}

#[test]
fn reports_parse_as_python_parses_them() {
    for case in list("reports") {
        let input = text(&case["text"]);
        let got = parse_report(input);
        assert_eq!(
            got.as_ref().map_or(Value::Null, report_json),
            case["report"],
            "{input:?}"
        );
        let Some(report) = got else { continue };
        for (answer, key) in [
            ("", ""),
            ("  alpha: sentence one  \n", "answer"),
            (&"\u{e9}".repeat(2100), "long"),
        ] {
            assert_eq!(
                json!(scope_text(&report, answer)),
                case["scope"][key],
                "{input:?} {key}"
            );
        }
        assert_eq!(
            json!(ref_lines(&report.refs)),
            case["ref_lines"],
            "{input:?}"
        );
    }
}

fn parts_json(parts: &[mem_core::synthesize::sections::Part]) -> Value {
    json!(parts.iter().map(|p| json!({"handle": p.handle, "heading": p.heading, "text": p.text, "sources": p.sources})).collect::<Vec<_>>())
}

fn selected_json(chosen: &[Selected]) -> Value {
    json!(
        chosen
            .iter()
            .map(|p| json!({
                "handle": p.handle,
                "units": p.units.iter().map(|u| json!([u.n, u.plain, u.refs])).collect::<Vec<_>>(),
                "bare": p.bare.iter().map(|u| u.n).collect::<Vec<_>>(),
                "sources": p.sources,
                "fingerprint": p.fingerprint,
            }))
            .collect::<Vec<_>>()
    )
}

/// Corpus texts whose load error the port cannot word (`load_error` is `Err(Unjudged)`), by place in the corpus.
/// 22: an undefined alias (`ComposerError`); 23: a Python tag (`ConstructorError`); 27: an impossible date
/// (`ValueError`). PyYAML certainly refuses all three, so `parts_of` still answers (no parts) and only the
/// wording is lost: the driver words the refusal itself. 34: `!!binary` with bad data, a tag PyYAML builds a value
/// from, which this loader does not: see `UNJUDGED`.
const UNWORDED: [usize; 4] = [22, 23, 27, 34];

/// Corpus texts the port cannot judge at all (`parts_of` is `Err(Unjudged)`): frontmatter with a tag PyYAML builds
/// a value from (`!!binary`, `!!set`, `!!omap`, `!!pairs`). The driver refuses the synthesis as unreadable and
/// writes nothing; nothing ordinary (CRLF, a lone CR, accents, code fences, links, bad YAML or dates) is here.
const UNJUDGED: [usize; 1] = [34];

#[test]
fn syntheses_give_the_parts_units_and_input_files_python_gives() {
    let resolve = |t: &str| format!("/R/{t}");
    let (mut unworded, mut unjudged) = (Vec::new(), Vec::new());
    for (at, case) in list("syntheses").iter().enumerate() {
        let input = text(&case["text"]);
        match load_error(input) {
            Ok(error) => assert_eq!(json!(error), case["error"], "case {at}"),
            Err(_) => unworded.push(at),
        }
        let Ok(parts) = parts_of(input) else {
            unjudged.push(at);
            continue;
        };
        assert_eq!(parts_json(&parts), case["parts"], "case {at}");
        assert_eq!(json!(units_text(&parts)), case["units_text"], "case {at}");
        let chosen = select(&parts, &BTreeMap::new());
        assert_eq!(selected_json(&chosen), case["select"], "case {at}");
        assert_eq!(json!(count_parts(input)), case["count_parts"], "case {at}");
        let Some(first) = chosen.first() else {
            continue;
        };
        let done = BTreeMap::from([(first.handle.clone(), first.fingerprint.clone())]);
        let handles: Vec<String> = select(&parts, &done)
            .into_iter()
            .map(|p| p.handle)
            .collect();
        assert_eq!(json!(handles), case["select_done"], "case {at}");
        for (key, picked) in [
            ("input_last", &chosen[chosen.len() - 1..]),
            ("input_all", &chosen[..]),
        ] {
            assert_eq!(
                json!(input_units(&parts, picked)),
                case[key]["units"],
                "case {at} {key}"
            );
            assert_eq!(
                json!(input_notes(picked, resolve)),
                case[key]["notes"],
                "case {at} {key}"
            );
        }
    }
    assert_eq!(unworded, UNWORDED, "load errors the port cannot word");
    assert_eq!(unjudged, UNJUDGED, "texts the port cannot judge");
}

#[test]
fn part_checks_follow_python() {
    for case in list("resolve_parts") {
        let parts: Vec<String> = case["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| text(p).to_owned())
            .collect();
        assert_eq!(
            json!(resolve_parts(&parts, text(&case["text"]))),
            case["out"],
            "{case}"
        );
    }
    for case in list("split_parts") {
        let got: Vec<Value> = split_parts(text(&case["text"]))
            .into_iter()
            .map(|(h, t)| json!([h, t]))
            .collect();
        assert_eq!(json!(got), case["out"], "{:?}", case["text"]);
    }
    for case in list("changed_outside") {
        let allowed: Vec<String> = case["allowed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| text(p).to_owned())
            .collect();
        let got = changed_outside(text(&case["before"]), text(&case["after"]), &allowed);
        if case["repeated"] == json!(false) {
            assert_eq!(json!(got), case["out"], "{case}");
            continue;
        }
        // Python keeps the last text of a repeated handle; the port also sees a change among the earlier ones.
        let python: Vec<String> = serde_json::from_value(case["out"].clone()).unwrap();
        assert!(python.iter().all(|h| got.contains(h)), "{case}");
    }
    let (before, after) = ("## a\nx\n## a\ny\n", "## a\nx2\n## a\ny\n");
    assert_eq!(changed_outside(before, after, &[]), ["a"]);
    let allowed = ["a".to_owned()];
    assert_eq!(
        changed_outside(before, after, &allowed),
        Vec::<String>::new()
    );
}

#[test]
fn answers_parse_as_python_parses_them() {
    for case in list("answers") {
        let got = parse_answer(text(&case["text"]));
        let found: Vec<Value> = got
            .found
            .iter()
            .map(|(p, n, t)| json!([p, num(n), t]))
            .collect();
        let expected = json!([found, got.unreadable, got.repeated, got.nothing]);
        assert_eq!(expected, case["out"], "{:?}", case["text"]);
    }
}

#[test]
fn the_done_list_reads_and_saves_as_python_does() {
    let saves: Vec<Save> = list("done_saves")
        .iter()
        .map(|s| {
            let entries = s[2]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), text(v).to_owned()))
                .collect();
            (text(&s[0]).to_owned(), text(&s[1]).to_owned(), entries)
        })
        .collect();
    for case in list("done") {
        let input = text(&case["text"]);
        let read = parse_done(input);
        if case["readable"] == json!(false) {
            assert!(read.is_err(), "{input:?}");
            continue;
        }
        let Ok(done) = read else { continue };
        let expected = case["saves"].as_array().unwrap();
        for (at, (store, handle, entries)) in saves.iter().enumerate() {
            let got = done.clone().saved(store, handle, entries);
            assert_eq!(json!(got), expected[at], "{input:?} save {at}");
        }
    }
    assert_eq!(
        Done::absent().saved("s", "a", &[]),
        "{\n \"s\": {\n  \"a\": {}\n }\n}\n"
    );
}

#[test]
fn lines_of_other_programs_are_read_as_python_reads_them() {
    for case in list("curate") {
        assert_eq!(
            json!(topics_without_synthesis(text(&case["text"]))),
            case["out"],
            "{:?}",
            case["text"]
        );
    }
    for case in list("attach") {
        let got: Vec<Value> = attach_lines(text(&case["text"]))
            .into_iter()
            .map(|(a, b)| json!([a, b]))
            .collect();
        assert_eq!(json!(got), case["out"], "{:?}", case["text"]);
    }
    for case in list("part_of") {
        assert_eq!(
            json!(part_of(text(&case["text"]))),
            case["out"],
            "{:?}",
            case["text"]
        );
    }
}

fn mem_check(v: &Value) -> MemCheck {
    v.as_i64().map_or(MemCheck::NotRun, |n| {
        MemCheck::Exit(i32::try_from(n).unwrap())
    })
}

fn topic_row(v: &Value) -> TopicRow {
    let n = |k: &str| usize::try_from(v[k].as_u64().unwrap()).unwrap();
    TopicRow {
        topic: text(&v["topic"]).to_owned(),
        parts: n("parts"),
        attached: n("attached"),
        fixed: n("fixed"),
        deleted: n("deleted"),
        reverted: n("reverted"),
        refs: n("refs"),
        refs_refused: n("refs_refused"),
        refs_none: n("refs_none"),
        mem_check: mem_check(&v["mem_check"]),
        cost: v["cost"].as_f64().unwrap(),
        status: text(&v["status"]).to_owned(),
    }
}

fn backfill_of(v: &Value) -> BackfillRow {
    let n = |k: &str| usize::try_from(v[k].as_u64().unwrap()).unwrap();
    BackfillRow {
        synthesis: text(&v["synthesis"]).to_owned(),
        parts: n("parts"),
        units: n("units"),
        proposed: n("proposed"),
        applied: n("applied"),
        refused: n("refused"),
        none: n("none"),
        unreadable: n("unreadable"),
        repeated: n("repeated"),
        mem_check: mem_check(&v["mem_check"]),
        cost: v["cost"].as_f64().unwrap(),
        status: text(&v["status"]).to_owned(),
    }
}

#[test]
fn rows_tables_and_statuses_print_as_python_prints_them() {
    let topics = &cases()["topic_rows"];
    let fresh = new_row("t", "x");
    assert_eq!(topic_row(&topics["new"]), fresh);
    let rows: Vec<TopicRow> = topics["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(topic_row)
        .collect();
    for (at, expected) in topics["tables"].as_array().unwrap().iter().enumerate() {
        assert_eq!(json!(table(&rows[..at])), *expected, "{at} rows");
    }
    for case in topics["dry"].as_array().unwrap() {
        let names: Vec<String> = case["topics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| text(t).to_owned())
            .collect();
        let got = dry_run_line(
            &names,
            case["budget"].as_f64().unwrap(),
            case["references"] == json!(true),
        );
        assert_eq!(json!(got), case["out"], "{case}");
    }
    for case in list("reference_status") {
        let got = reference_status(&backfill_of(&case["result"]), text(&case["topic"]));
        assert_eq!(json!(got), case["out"], "{case}");
    }
    let backfill = &cases()["backfill"];
    assert_eq!(backfill_of(&backfill["row"]), backfill_row("h", 4, 9, "ok"));
    let brows: Vec<BackfillRow> = backfill["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(backfill_of)
        .collect();
    for (at, expected) in backfill["tables"].as_array().unwrap().iter().enumerate() {
        assert_eq!(json!(backfill_table(&brows[..at])), *expected, "{at} rows");
    }
}

#[test]
fn proposals_and_summaries_follow_python() {
    let case = &cases()["proposals"];
    let chosen: Vec<Selected> = case["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| Selected {
            handle: text(&p[0]).to_owned(),
            units: p[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|u| mem_core::synthesize::units_view::Unit {
                    n: usize::try_from(u[0].as_u64().unwrap()).unwrap(),
                    plain: text(&u[1]).to_owned(),
                    refs: Vec::new(),
                })
                .collect(),
            bare: Vec::new(),
            sources: Vec::new(),
            fingerprint: String::new(),
        })
        .collect();
    for run in case["runs"].as_array().unwrap() {
        let found: Vec<(String, Number, String)> = run["found"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    text(&f[0]).to_owned(),
                    number_of(&f[1]),
                    text(&f[2]).to_owned(),
                )
            })
            .collect();
        let got = proposals("syn", &chosen, &found);
        assert_eq!(
            (json!(got.lines), json!(got.none), json!(got.logs)),
            (
                run["lines"].clone(),
                run["none"].clone(),
                run["logs"].clone()
            )
        );
    }
    for case in list("summary") {
        let s = &case["session"];
        let n = |k: &str| usize::try_from(s[k].as_u64().unwrap()).unwrap();
        let costs = s["costs"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_f64().unwrap()))
            .collect();
        let got = summary(&Session {
            role: text(&s["role"]).to_owned(),
            model: text(&s["model"]).to_owned(),
            costs,
            cost: s["cost"].as_f64().unwrap(),
            wall: s["wall"].as_f64().unwrap(),
            writes: n("writes"),
            write_errors: n("write_errors"),
            denied: n("denied"),
            tool_errors: n("tool_errors"),
            has_result: s["has_result"] == json!(true),
            error: s["error"] == json!(true),
        });
        let costs: serde_json::Map<String, Value> = got
            .costs
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        assert_eq!(
            json!({
                "role": got.role, "model": got.model, "costs": costs, "cost": got.cost, "wall": got.wall,
                "writes": got.writes, "write_errors": got.write_errors, "denied": got.denied,
                "tool_errors": got.tool_errors, "ok": got.ok,
            }),
            case["out"]
        );
    }
}
