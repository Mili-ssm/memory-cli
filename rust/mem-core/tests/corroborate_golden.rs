//! The pure core of `mem-corroborate` against what Python 3.12 gave for hand-picked and seeded
//! random lessons, registries, states and model answers (`tests/golden/corroborate/cases.json`, made by `generate.py`
//! beside it).

use mem_core::corroborate::{
    Action, CheckItem, Group, Item, Lesson, Project, ProjectMemories, Proposal, actions,
    check_lines, collect, counted_projects, fill_candidates, fill_lines, fill_problem,
    fill_records, fill_wont_write, fingerprint, lesson_fingerprint, lesson_lines, reword_blocks,
    reword_candidates, reword_key, reword_open, reword_outcome, reword_state_after,
    reword_survivors, same_text, validate_check, validate_fill, validate_groups, validate_reword,
    validate_verdicts, verification_lines,
};
#[cfg(unix)]
use mem_core::corroborate::{CODEX_IO_ADDENDUM, SessionLimits, session_spec};
use mem_core::memories::{
    Attempts, KINDS, Memory, ORIGINS, REACHES, STATUSES, Scope, TRIAGES, WEIGHTS, attempt_count,
    claim_digest, fill_key,
};
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_state};
#[cfg(unix)]
use mem_core::{headless, runner};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn cases() -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/corroborate/cases.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("the golden file"))
            .expect("JSON")
    })
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().expect("a list")
}

fn text(v: &Value) -> &str {
    v.as_str().expect("a string")
}

fn strings(v: &Value) -> Vec<String> {
    list(v).iter().map(|s| text(s).to_owned()).collect()
}

/// The word of a vocabulary the field names.
fn word(row: &Value, field: &str, words: &[&'static str]) -> Option<&'static str> {
    let value = row.get(field)?.as_str()?;
    Some(
        words
            .iter()
            .copied()
            .find(|w| *w == value)
            .unwrap_or_else(|| panic!("{value} is a word of {field}")),
    )
}

fn memory(row: &Value, scope: Scope) -> Memory {
    let opt = |field: &str| row.get(field).and_then(Value::as_str).map(str::to_owned);
    let many = |field: &str| row.get(field).map(strings).unwrap_or_default();
    let mut m = Memory::base(scope, text(&row["handle"]));
    m.kind = word(row, "kind", &KINDS).expect("kind");
    m.claim = opt("claim").expect("claim");
    m.created = opt("created");
    m.status = word(row, "status", &STATUSES).expect("status");
    m.context = opt("context");
    m.valid_until = opt("valid_until");
    m.sources = many("sources");
    m.error = opt("error");
    m.promote = word(row, "promote", &["no"]);
    m.origin = word(row, "origin", &ORIGINS);
    m.reach = word(row, "reach", &REACHES);
    m.weight = word(row, "weight", &WEIGHTS);
    m.owner_confirmed = opt("owner_confirmed");
    m.general = opt("general");
    m.log = many("log");
    m.body = opt("body").unwrap_or_default();
    m.short = opt("short");
    m.topic = opt("topic");
    m.triage = word(row, "triage", &TRIAGES);
    m.load = word(row, "load", &["no", "index"]);
    m.versions = many("versions");
    m.released = opt("released");
    m.reviewed = opt("reviewed");
    m.reworded = opt("reworded");
    m.reword_failed = opt("reword_failed");
    m.last_observed = opt("last_observed");
    m
}

/// `null` for an unknown answer from git, else the tracked handles.
fn tracked(v: &Value) -> Option<HashSet<String>> {
    v.is_array().then(|| strings(v).into_iter().collect())
}

fn memories(rows: &Value, scope: Scope) -> Vec<Memory> {
    list(rows).iter().map(|row| memory(row, scope)).collect()
}

fn lesson(row: &Value) -> Lesson {
    let scope = match text(&row["scope"]) {
        "global" => Scope::Global,
        _ => Scope::Project,
    };
    Lesson {
        id: text(&row["id"]).to_owned(),
        scope,
        project: (!row["project"].is_null()).then(|| Project {
            path: PathBuf::from(text(&row["project"]["path"])),
            key: text(&row["project"]["key"]).to_owned(),
        }),
        memory: memory(&row["memory"], scope),
    }
}

fn lessons(rows: &Value) -> Vec<Lesson> {
    list(rows).iter().map(lesson).collect()
}

fn group(row: &Value) -> Group {
    Group {
        ids: strings(&row["ids"]),
        claim: text(&row["claim"]).to_owned(),
        context: text(&row["context"]).to_owned(),
    }
}

fn group_rows(groups: &[Group]) -> Value {
    groups
        .iter()
        .map(|g| json!({"ids": g.ids, "claim": g.claim, "context": g.context}))
        .collect()
}

fn answer(row: &Value) -> PyValue {
    parse_value_state(text(&row["raw"]))
        .expect("held")
        .expect("JSON")
}

/// The fields an action sets, under Python's names.
fn action_row(a: &Action) -> Value {
    let mut row = Map::new();
    row.insert("kind".into(), a.kind.name().into());
    let texts = [
        ("keep", a.keep.as_deref()),
        ("drop", a.drop.as_deref()),
        ("claim", a.claim.as_deref()),
        ("context", a.context.as_deref()),
        ("record_kind", a.record_kind),
        ("weight", a.weight),
        ("target", a.target.as_deref()),
        ("entry", a.entry.as_deref()),
        ("member", a.member.as_deref()),
    ];
    for (name, value) in texts {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            row.insert(name.into(), value.into());
        }
    }
    if let Some(project) = &a.project {
        row.insert("project".into(), project.path.to_str().into());
    }
    for (name, values) in [
        ("entries", &a.entries),
        ("members", &a.members),
        ("cases", &a.cases),
    ] {
        if !values.is_empty() {
            row.insert(name.into(), json!(values));
        }
    }
    Value::Object(row)
}

#[test]
fn fingerprints_and_prompt_lines_are_pythons_bytes() {
    for case in list(&cases()["fingerprints"]) {
        let found = lessons(&case["lessons"]);
        let each: Vec<String> = found.iter().map(lesson_fingerprint).collect();
        assert_eq!(
            each,
            strings(&case["each"]),
            "Python encodes {}",
            case["encoded"]
        );
        assert_eq!(fingerprint(&found), text(&case["all"]));
        assert_eq!(lesson_lines(&found), strings(&case["lines"]));
    }
}

#[test]
fn collect_takes_the_same_lessons_in_the_same_order() {
    let today = text(&cases()["today"]);
    for (i, case) in list(&cases()["collect"]).iter().enumerate() {
        let projects = list(&case["projects"])
            .iter()
            .map(|p| ProjectMemories {
                project: Project {
                    path: PathBuf::from(text(&p["path"])),
                    key: text(&p["key"]).to_owned(),
                },
                lapsed: p["lapsed"].as_i64(),
                tracked: tracked(&p["tracked"]),
                memories: memories(&p["memories"], Scope::Project),
            })
            .collect::<Vec<_>>();
        let global = memories(&case["global"], Scope::Global);
        let ids: Vec<String> = collect(&projects, global, today, case["lapsed"].as_i64())
            .into_iter()
            .map(|x| x.id)
            .collect();
        assert_eq!(ids, strings(&case["lessons"]), "collect case {i}");
    }
}

#[test]
fn counted_projects_and_tracked_memories_match_python() {
    // the golden's paths and order are POSIX: on Windows pathlib folds case, so these cases do not hold there
    let posix = cfg!(not(windows));
    for case in list(&cases()["counted"]).iter().filter(|_| posix) {
        let registry = strings(&case["registry"]);
        let temp: HashSet<String> = strings(&case["temp"]).into_iter().collect();
        let got = counted_projects(
            registry.iter().map(Path::new),
            |path| path.to_str().is_some_and(|p| temp.contains(p)),
            |path| case["folders"][path.to_str()?].as_str().map(PathBuf::from),
        );
        let got: Vec<&str> = got.iter().filter_map(|p| p.to_str()).collect();
        assert_eq!(got, strings(&case["projects"]), "{}", case["registry"]);
    }
    for case in list(&cases()["tracked"]) {
        let project = ProjectMemories {
            project: Project {
                path: PathBuf::from("/w/a"),
                key: String::new(),
            },
            lapsed: None,
            tracked: tracked(&case["tracked"]),
            memories: strings(&case["handles"])
                .iter()
                .map(|h| Memory::base(Scope::Project, h))
                .collect(),
        };
        let kept: Vec<&str> = project
            .repository_free()
            .map(|m| m.handle.as_str())
            .collect();
        assert_eq!(kept, strings(&case["kept"]), "{}", case["tracked"]);
    }
}

#[test]
fn groups_are_judged_as_python_judges_them() {
    for case in list(&cases()["groups"]) {
        let found = lessons(&case["lessons"]);
        for row in list(&case["answers"]) {
            let (kept, reasons) = validate_groups(&answer(row), &found);
            let label = text(&row["raw"]);
            assert_eq!(group_rows(&kept), row["kept"], "{label}");
            assert_eq!(reasons, strings(&row["reasons"]), "{label}");
            assert_eq!(
                verification_lines(&kept, &found),
                strings(&row["lines"]),
                "{label}"
            );
        }
    }
}

#[test]
fn verdicts_keep_the_groups_python_keeps() {
    for case in list(&cases()["verdicts"]) {
        let groups: Vec<Group> = list(&case["groups"]).iter().map(group).collect();
        for row in list(&case["answers"]) {
            let (kept, reasons) = validate_verdicts(&answer(row), &groups);
            let label = text(&row["raw"]);
            assert_eq!(group_rows(&kept), row["kept"], "{label}");
            assert_eq!(reasons, strings(&row["reasons"]), "{label}");
        }
    }
}

#[test]
fn a_group_gives_pythons_actions_in_pythons_order() {
    let rows = list(&cases()["actions"]);
    for (i, case) in rows.iter().enumerate() {
        let got: Vec<Value> = actions(&group(&case["group"]), &lessons(&case["lessons"]))
            .iter()
            .map(action_row)
            .collect();
        assert_eq!(&got, list(&case["actions"]), "actions case {i}");
    }
    assert!(rows.len() > 100, "the corpus is read");
}

/// A generated store: the projects with their memories, and the global memories.
fn store(row: &Value) -> (Vec<ProjectMemories>, Vec<Memory>) {
    let found = list(&row["projects"])
        .iter()
        .map(|p| ProjectMemories {
            project: Project {
                path: PathBuf::from(text(&p["path"])),
                key: text(&p["key"]).to_owned(),
            },
            lapsed: None,
            tracked: tracked(&p["tracked"]),
            memories: memories(&p["memories"], Scope::Project),
        })
        .collect();
    (found, memories(&row["global"], Scope::Global))
}

fn ids(items: &[Item<'_>]) -> Vec<String> {
    items.iter().map(|(id, _)| id.clone()).collect()
}

#[test]
fn the_fill_takes_pythons_lessons_keys_and_digests() {
    let today = text(&cases()["today"]);
    for (i, case) in list(&cases()["fill"]).iter().enumerate() {
        let (found, global) = store(&case["store"]);
        let records = fill_records(&found, &global);
        let rows: Value = records
            .iter()
            .map(|r| json!([r.id, r.project.and_then(|p| p.path.to_str())]))
            .collect();
        assert_eq!(rows, case["records"], "fill case {i}");
        let project = |p: Option<&Project>| p.map(|p| p.key.clone());
        for (n, r) in records.iter().enumerate() {
            let key = project(r.project);
            let handle = &r.memory.handle;
            assert_eq!(fill_key(key.as_deref(), handle), text(&case["keys"][n]));
            assert_eq!(
                reword_key(key.as_deref(), handle),
                text(&case["reword_keys"][n])
            );
            assert_eq!(claim_digest(&r.memory.claim), text(&case["digests"][n]));
        }
        let attempts = Attempts::from_lessons(case["attempts"].as_object().expect("map").clone());
        let taken = |cap, attempts| {
            fill_candidates(&found, &global, today, cap, attempts).expect("small counts")
        };
        let all = taken(100, None);
        assert_eq!(ids(&all), strings(&case["candidates"]), "fill case {i}");
        assert_eq!(fill_lines(&all), text(&case["lines"]), "fill case {i}");
        assert_eq!(
            ids(&taken(100, Some(&attempts))),
            strings(&case["automatic"]),
            "fill case {i}"
        );
        assert_eq!(
            ids(&taken(2, Some(&attempts))),
            strings(&case["capped"]),
            "fill case {i}"
        );
        let wont: Value = records
            .iter()
            .map(|r| {
                let key = project(r.project);
                fill_wont_write(r.memory, key.as_deref(), &attempts, today).expect("small counts")
            })
            .collect::<Vec<bool>>()
            .into();
        assert_eq!(wont, case["wont_write"], "fill case {i}");
    }
}

#[test]
fn an_odd_attempt_entry_counts_as_python_counts_it() {
    for case in list(&cases()["attempts"]) {
        let got = attempt_count(Some(&case["entry"]), "d").expect("small counts");
        assert_eq!(Some(got), case["count"].as_i64(), "{}", case["entry"]);
    }
}

#[test]
fn the_fills_answers_are_judged_and_printed_as_python_does() {
    let check = &cases()["check"];
    let asked = strings(&check["ids"]);
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    for row in list(&check["validate"]) {
        let got = validate_check(&answer(row), &asked).map(|seen| json!(seen));
        assert_eq!(got.unwrap_or(Value::Null), row["seen"], "{}", row["raw"]);
    }
    let one = parse_value_state(r#"{"verdicts": [{"id": "a", "faithful": true}]}"#)
        .expect("held")
        .expect("JSON");
    assert_eq!(
        json!(validate_check(&one, &[]).expect("usable")),
        check["none_asked"]
    );
    let items: Vec<CheckItem<'_>> = list(&check["items"])
        .iter()
        .map(|x| CheckItem {
            id: text(&x[0]),
            claim: text(&x[1]),
            context: x[2].as_str(),
            short: text(&x[3]),
        })
        .collect();
    assert_eq!(check_lines(&items), text(&check["lines"]));
    assert_eq!(check_lines(&[]), text(&check["no_lines"]));

    let fill = &cases()["fill_answers"];
    for row in list(&fill["problems"]) {
        let got = fill_problem(text(&row["short"]), text(&row["topic"]));
        assert_eq!(got.as_deref(), row["problem"].as_str(), "{row}");
    }
    let asked = strings(&fill["ids"]);
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    for row in list(&fill["validate"]) {
        let (kept, reasons) = validate_fill(&answer(row), &asked);
        let kept: Value = kept
            .into_iter()
            .map(|item| {
                let mut fields = json!({"short": item.short, "topic": item.topic});
                if let Some(problem) = item.problem {
                    fields["problem"] = problem.into();
                }
                json!([item.id, fields])
            })
            .collect();
        assert_eq!(kept, row["kept"], "{}", row["raw"]);
        assert_eq!(reasons, strings(&row["reasons"]), "{}", row["raw"]);
    }
}

#[test]
fn the_rewording_takes_pythons_lessons() {
    let today = text(&cases()["today"]);
    let day = |back: u32| format!("2026-12-{:02}", 18 - back);
    for (i, case) in list(&cases()["reword"]).iter().enumerate() {
        let (found, global) = store(&case["store"]);
        let state = parse_value_state(text(&case["state"]))
            .expect("held")
            .expect("JSON");
        for (every, name) in [(false, "candidates"), (true, "every")] {
            let got = reword_candidates(&found, &global, today, &state, every);
            assert_eq!(ids(&got), strings(&case[name]), "reword case {i} {name}");
        }
        let open: Value = fill_records(&found, &global)
            .iter()
            .map(|r| json!([0, 2, 17].map(|back| reword_open(r.memory, &day(back)))))
            .collect();
        assert_eq!(open, case["open"], "reword case {i}");
    }
}

/// `[id, scope, memory, path?]` rows as the memories they describe.
fn held(rows: &Value) -> Vec<(String, Memory)> {
    list(rows)
        .iter()
        .map(|row| {
            let scope = match text(&row[1]) {
                "global" => Scope::Global,
                _ => Scope::Project,
            };
            let mut m = memory(&row[2], scope);
            m.path = row[3].as_str().map(PathBuf::from);
            (text(&row[0]).to_owned(), m)
        })
        .collect()
}

fn items(held: &[(String, Memory)]) -> Vec<Item<'_>> {
    held.iter().map(|(id, m)| (id.clone(), m)).collect()
}

fn pairs<T: serde::Serialize>(rows: &[(String, T)]) -> Value {
    rows.iter().map(|(id, x)| json!([id, x])).collect()
}

#[test]
fn the_rewordings_answers_are_judged_and_printed_as_python_does() {
    for (i, case) in list(&cases()["reword_answers"]).iter().enumerate() {
        let held = held(&case["items"]);
        let items = items(&held);
        let proposed: Vec<Proposal> = validate_reword(&answer(case), &items).expect("a list");
        let rows: HashMap<&str, Value> = proposed
            .iter()
            .map(|p| {
                let row = json!({"id": p.id, "short": p.short, "problem": p.problem});
                (p.id.as_str(), row)
            })
            .collect();
        let expected: HashMap<&str, Value> = list(&case["proposed"])
            .iter()
            .map(|row| (text(&row["id"]), row.clone()))
            .collect();
        assert_eq!(rows, expected, "reword answer {i}");
        let (kept, refused) = reword_survivors(&proposed, &items);
        let kept: Value = kept.iter().map(|(id, _, s)| json!([id, s])).collect();
        assert_eq!(kept, case["kept"], "reword answer {i}");
        assert_eq!(pairs(&refused), case["refused"], "reword answer {i}");
        let accepted = strings(&case["accepted"]);
        let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
        let outcome = reword_outcome(&items, &proposed, &accepted);
        assert_eq!(pairs(&outcome), case["outcome"], "reword answer {i}");
        assert_eq!(reword_blocks(&items), text(&case["blocks"]), "answer {i}");
    }
    for raw in list(&cases()["bad_reword_answers"]) {
        let raw = parse_value_state(text(raw)).expect("held").expect("JSON");
        assert!(validate_reword(&raw, &[]).is_err(), "{raw:?}");
    }
    for row in list(&cases()["same"]) {
        let got = same_text(text(&row["a"]), text(&row["b"]));
        assert_eq!(Some(got), row["same"].as_bool(), "{row}");
    }
}

#[test]
fn the_state_after_a_rewording_is_pythons() {
    for (i, case) in list(&cases()["state_after"]).iter().enumerate() {
        let held = held(&case["items"]);
        let state = parse_value_state(text(&case["state"]))
            .expect("held")
            .expect("JSON");
        let outcome: Vec<(String, &str)> = list(&case["outcome"])
            .iter()
            .map(|pair| (text(&pair[0]).to_owned(), text(&pair[1])))
            .collect();
        let known: HashMap<&str, Option<&Path>> = case["where"]
            .as_object()
            .expect("a map")
            .iter()
            .map(|(id, folder)| (id.as_str(), folder.as_str().map(Path::new)))
            .collect();
        let (new, giveup) = reword_state_after(&state, &items(&held), &outcome, &known, |folder| {
            text(&case["keys"][folder.to_str().expect("UTF-8")]).to_owned()
        });
        assert_eq!(new.dumps(Mode::Ascii), text(&case["new"]), "state {i}");
        assert_eq!(giveup, strings(&case["giveup"]), "state {i}");
    }
}

/// A POSIX golden: on Windows the folder of a permission rule and of `-C` is written otherwise.
#[cfg(unix)]
#[test]
fn a_session_of_either_runner_has_the_command_line_of_python() {
    let cases = list(&cases()["sessions"]);
    assert_eq!(cases.len(), 2);
    for case in cases {
        let brief = text(&case["brief"]);
        let limits = SessionLimits {
            model: text(&case["model"]),
            max_budget: case["budget"].as_f64().expect("a number"),
        };
        let work = Path::new(text(&case["work"]));
        let settings = Path::new(text(&case["settings"]));
        let spec = session_spec("claude", work, brief, settings, limits);
        assert_eq!(headless::command(&spec), strings(&case["claude"]));
        let codex = runner::codex_command(&spec, "codex", work, true).expect("a codex model");
        assert_eq!(codex, strings(&case["codex"]));
        assert_eq!(
            format!("{brief}\n\n{CODEX_IO_ADDENDUM}"),
            text(&case["codex_prompt"])
        );
    }
}
