//! The pure part of the Applier: the `mem` arguments and cases of an action, the rows of a plan, and what a verdict
//! says about a group (`_remember_args`, `stable_key`, `planned`, `refused_by_verdict`, `has_verdict`).

use super::{Action, Lesson};
use crate::memories::{case_of, fill_key, session_key};
use crate::py::json::value::PyValue;

/// The body of every record the pass writes.
pub const REMEMBER_BODY: &str = "Written by the corroboration pass; its sightings are the sessions and projects in `sources`.\n";

/// A case as `mem confirm` takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseArgs {
    pub entry: String,
    pub outcome: String,
    pub seen_on: String,
}

/// The first case of the log entries that reads as one: its outcome and date.
#[must_use]
pub fn first_case(cases: &[String]) -> Option<(String, String)> {
    let case = cases.iter().find_map(|raw| case_of(raw))?;
    Some((case.outcome.to_owned(), case.on))
}

/// The cases of `add_cases`: each case whose session one of `entries` names, with the first such entry.
#[must_use]
pub fn case_confirms(entries: &[String], cases: &[String]) -> Vec<CaseArgs> {
    cases
        .iter()
        .filter_map(|raw| {
            let case = case_of(raw)?;
            let entry = entries
                .iter()
                .find(|e| session_key(e).as_deref() == Some(case.session))?;
            Some(CaseArgs {
                entry: entry.clone(),
                outcome: case.outcome.to_owned(),
                seen_on: case.on,
            })
        })
        .collect()
}

/// `_remember_args`: the `mem remember --global` call that writes the record of a `write_global` action.
#[must_use]
pub fn remember_args(action: &Action) -> Vec<String> {
    let mut args = vec![
        "remember".to_owned(),
        "--global".to_owned(),
        format!("--kind={}", action.record_kind.unwrap_or("None")),
        format!("--claim={}", action.claim.as_deref().unwrap_or("None")),
    ];
    if let Some(context) = action.context.as_deref().filter(|c| !c.is_empty()) {
        args.push(format!("--context={context}"));
    }
    args.extend(["--origin", "transcript", "--reach", "general", "--weight"].map(str::to_owned));
    args.push(action.weight.unwrap_or_default().to_owned());
    args.extend(action.entries.iter().map(|e| format!("--source={e}")));
    args.extend(["--body-file", "-"].map(str::to_owned));
    args
}

/// The name of a lesson that does not change between runs.
#[must_use]
pub fn stable_key(lesson: &Lesson) -> String {
    fill_key(
        lesson.project.as_ref().map(|p| p.key.as_str()),
        &lesson.memory.handle,
    )
}

/// `planned`: each action as the fields it sets, in Python's order; a project is its key.
#[must_use]
pub fn planned(actions: &[Action]) -> Vec<Vec<(String, PyValue)>> {
    actions.iter().map(row).collect()
}

fn row(action: &Action) -> Vec<(String, PyValue)> {
    let text = |v: Option<&str>| {
        v.filter(|v| !v.is_empty())
            .map(|v| PyValue::Str(v.to_owned()))
    };
    let list = |v: &[String]| {
        (!v.is_empty()).then(|| PyValue::List(v.iter().cloned().map(PyValue::Str).collect()))
    };
    [
        ("kind", text(Some(action.kind.name()))),
        ("keep", text(action.keep.as_deref())),
        ("drop", text(action.drop.as_deref())),
        (
            "project",
            text(action.project.as_ref().map(|p| p.key.as_str())),
        ),
        ("claim", text(action.claim.as_deref())),
        ("context", text(action.context.as_deref())),
        ("record_kind", text(action.record_kind)),
        ("weight", text(action.weight)),
        ("entries", list(&action.entries)),
        ("members", list(&action.members)),
        ("target", text(action.target.as_deref())),
        ("entry", text(action.entry.as_deref())),
        ("member", text(action.member.as_deref())),
        ("cases", list(&action.cases)),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name.to_owned(), value?)))
    .collect()
}

/// The verdicts whose `group` is the number `n` (`==` of Python without a `bool`).
fn verdicts_of(data: &PyValue, n: i128) -> Vec<&PyValue> {
    let Some(PyValue::List(items)) = data.get("verdicts") else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|v| match v.get("group") {
            Some(PyValue::Int(group)) => *group == n,
            #[expect(
                clippy::cast_precision_loss,
                clippy::float_cmp,
                reason = "Python's `==` of a float and a group's number, which is small"
            )]
            Some(PyValue::Float(group)) => *group == n as f64,
            _ => false,
        })
        .collect()
}

/// True when exactly one verdict names group `n` and its `same` or `general` is present and not `true`.
#[must_use]
pub fn refused_by_verdict(data: &PyValue, n: i128) -> bool {
    let found = verdicts_of(data, n);
    found.len() == 1
        && ["same", "general"]
            .iter()
            .any(|key| found[0].get(key).is_some_and(|v| *v != PyValue::Bool(true)))
}

#[must_use]
pub fn has_verdict(data: &PyValue, n: i128) -> bool {
    !verdicts_of(data, n).is_empty()
}

#[cfg(test)]
mod tests {
    use super::{CaseArgs, case_confirms, first_case, has_verdict, refused_by_verdict};
    use crate::py::json::value::parse_value;

    #[test]
    fn a_verdict_refuses_only_when_it_is_the_one_and_says_no_to_same_or_general() {
        // (the answer, refused, has a verdict) for group 1
        for (answer, refused, found) in [
            (r#"{"verdicts": [{"group": 1, "same": false}]}"#, true, true),
            (
                r#"{"verdicts": [{"group": 1.0, "general": null}]}"#,
                true,
                true,
            ),
            (r#"{"verdicts": [{"group": 1, "same": "yes"}]}"#, true, true),
            (r#"{"verdicts": [{"group": 1, "same": 1}]}"#, true, true),
            (
                r#"{"verdicts": [{"group": 1, "faithful": false}]}"#,
                false,
                true,
            ),
            (r#"{"verdicts": [{"group": 1}]}"#, false, true),
            (
                r#"{"verdicts": [{"group": 1, "same": false}, {"group": 1}]}"#,
                false,
                true,
            ),
            (
                r#"{"verdicts": [{"group": true, "same": false}]}"#,
                false,
                false,
            ),
            (
                r#"{"verdicts": [{"group": "1", "same": false}, 3, null]}"#,
                false,
                false,
            ),
            (r#"{"verdicts": {"group": 1}}"#, false, false),
            (r#"[{"group": 1}]"#, false, false),
            ("null", false, false),
        ] {
            let data = parse_value(answer).expect("held").expect("json");
            assert_eq!(refused_by_verdict(&data, 1), refused, "{answer}");
            assert_eq!(has_verdict(&data, 1), found, "{answer}");
        }
    }

    #[test]
    fn a_case_goes_to_the_first_entry_of_its_session() {
        let text =
            |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_owned()).collect() };
        let entries = text(&["session a project 111111111111", "session a"]);
        let cases = text(&[
            "junk",
            "2026-11-02 session b worked",
            "2026-11-03 session a failed",
        ]);
        assert_eq!(
            case_confirms(&entries, &cases),
            [CaseArgs {
                entry: entries[0].clone(),
                outcome: "failed".to_owned(),
                seen_on: "2026-11-03".to_owned(),
            }]
        );
        assert_eq!(
            first_case(&cases),
            Some(("worked".to_owned(), "2026-11-02".to_owned()))
        );
    }
}
