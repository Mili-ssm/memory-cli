//! The first half of the pure core of `mem-corroborate` against what Python 3.12 gave for hand-picked and seeded
//! random lessons, registries and model answers (`tests/golden/corroborate/cases.json`, made by `generate.py`
//! beside it).

use mem_core::corroborate::{
    Action, Group, Lesson, Project, ProjectMemories, actions, collect, counted_projects,
    fingerprint, lesson_fingerprint, lesson_lines, repository_free, validate_groups,
    validate_verdicts, verification_lines,
};
use mem_core::memories::{KINDS, Memory, ORIGINS, REACHES, STATUSES, Scope, WEIGHTS};
use mem_core::py::json::value::{PyValue, parse_value_state};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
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
    m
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
                memories: memories(&p["memories"], Scope::Project),
            })
            .collect();
        let global = memories(&case["global"], Scope::Global);
        let ids: Vec<String> = collect(projects, global, today, case["lapsed"].as_i64())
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
        let got = counted_projects(registry.iter().map(Path::new), |path| {
            case["folders"][path.to_str()?].as_str().map(PathBuf::from)
        });
        let got: Vec<&str> = got.iter().filter_map(|p| p.to_str()).collect();
        assert_eq!(got, strings(&case["projects"]), "{}", case["registry"]);
    }
    for case in list(&cases()["tracked"]) {
        let all = strings(&case["handles"])
            .iter()
            .map(|h| Memory::base(Scope::Project, h))
            .collect();
        let tracked: Option<HashSet<String>> = case["tracked"]
            .is_array()
            .then(|| strings(&case["tracked"]).into_iter().collect());
        let kept: Vec<String> = repository_free(all, tracked.as_ref())
            .into_iter()
            .map(|m| m.handle)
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
