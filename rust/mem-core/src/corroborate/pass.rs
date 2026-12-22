//! The pure steps of one `run` (`run.py`, `_blank_line` to `_next_state`): the log line, why a run is skipped, what
//! the sessions' answers count, the refusal marks, the retries and the next `seen.json`.

use super::{
    Group, Lesson, actions, has_verdict, lesson_fingerprint, planned, refused_by_verdict,
    stable_key,
};
use crate::py::json::value::PyValue;
use std::collections::{BTreeSet, HashMap};

/// Runs that end with a failed action or an unusable answer on the same lessons before the run gives up.
pub const MAX_RETRIES: i128 = 2;

/// The keys and values of a JSON object, in the order they are written.
pub type Pairs = Vec<(String, PyValue)>;

/// The line of `log.jsonl` that a run builds: counts only.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Line {
    pub t: String,
    pub lessons: usize,
    pub groups: usize,
    pub proposed: usize,
    pub verified: usize,
    pub dropped: usize,
    pub written: u64,
    pub sightings: u64,
    pub links: u64,
    pub merges: u64,
    pub refused: u64,
    pub failed_actions: u64,
    pub cases: u64,
    pub skipped: Option<&'static str>,
    pub cost: f64,
    pub tokens: i64,
    pub runner: &'static str,
    pub failed: Option<String>,
    pub ms: i64,
}

fn text(value: Option<&str>) -> PyValue {
    value.map_or(PyValue::Null, |v| PyValue::Str(v.to_owned()))
}

fn int(value: impl TryInto<i128>) -> PyValue {
    PyValue::Int(value.try_into().unwrap_or(i128::MAX))
}

impl Line {
    #[must_use]
    pub fn entries(&self) -> Pairs {
        [
            ("t", text(Some(&self.t))),
            ("lessons", int(self.lessons)),
            ("groups", int(self.groups)),
            ("proposed", int(self.proposed)),
            ("verified", int(self.verified)),
            ("dropped", int(self.dropped)),
            ("written", int(self.written)),
            ("sightings", int(self.sightings)),
            ("links", int(self.links)),
            ("merges", int(self.merges)),
            ("refused", int(self.refused)),
            ("failed_actions", int(self.failed_actions)),
            ("cases", int(self.cases)),
            ("skipped", text(self.skipped)),
            ("cost", PyValue::Float(self.cost)),
            ("tokens", int(self.tokens)),
            ("runner", text(Some(self.runner))),
            ("failed", text(self.failed.as_deref())),
            ("ms", int(self.ms)),
        ]
        .map(|(key, value)| (key.to_owned(), value))
        .into()
    }

    /// What `run` prints for a line (`cli.summary`).
    #[must_use]
    pub fn summary(&self) -> String {
        if let Some(failed) = &self.failed {
            return format!("mem-corroborate: failed: {failed}");
        }
        if let Some(skipped) = self.skipped {
            return format!("mem-corroborate: skipped: {skipped}");
        }
        let more = if self.failed_actions > 0 {
            format!(", {} failed (tried again next run)", self.failed_actions)
        } else {
            String::new()
        };
        format!(
            "mem-corroborate: {} lessons, {} of {} groups applied: {} written, {} sightings, {} links, {} merges, \
             {} refused{more}",
            self.lessons,
            self.verified,
            self.proposed,
            self.written,
            self.sightings,
            self.links,
            self.merges,
            self.refused
        )
    }
}

/// `_skip_reason`; `from_file` is a run over `--groups` or a dry run, which never skips on the fingerprint.
#[must_use]
pub fn skip_reason(
    lessons: usize,
    always: bool,
    seen: &Pairs,
    fingerprint: &str,
) -> Option<&'static str> {
    if lessons == 0 {
        Some("no lessons")
    } else if !always && entry(seen, "fingerprint").and_then(PyValue::as_text) == Some(fingerprint)
    {
        Some("nothing new")
    } else {
        None
    }
}

fn entry<'a>(pairs: &'a Pairs, key: &str) -> Option<&'a PyValue> {
    pairs.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// The marks of `seen.json`: stable key of a lesson to the fingerprint it had when its group was refused.
#[must_use]
pub fn refused_marks(seen: &Pairs) -> Pairs {
    match entry(seen, "refused") {
        Some(PyValue::Dict(marks)) => marks.clone(),
        _ => Vec::new(),
    }
}

fn by_id(lessons: &[Lesson]) -> HashMap<&str, &Lesson> {
    lessons.iter().map(|x| (x.id.as_str(), x)).collect()
}

/// A refused group waits until one of its lessons changes: every mark must still hold.
#[must_use]
pub fn without_refused(proposed: Vec<Group>, lessons: &[Lesson], marks: &Pairs) -> Vec<Group> {
    let known = by_id(lessons);
    proposed
        .into_iter()
        .filter(|g| {
            !g.ids.iter().all(|id| {
                known.get(id.as_str()).is_some_and(|x| {
                    entry(marks, &stable_key(x)).and_then(PyValue::as_text)
                        == Some(lesson_fingerprint(x).as_str())
                })
            })
        })
        .collect()
}

/// What the sessions (or a reviewed groups file) decided about the lessons.
#[derive(Debug, Clone)]
pub struct Judged {
    pub proposal: PyValue,
    pub proposed: Vec<Group>,
    pub reasons: Vec<String>,
    pub kept: Vec<Group>,
    pub vreasons: Vec<String>,
    pub verdicts: PyValue,
    /// A session left no usable file: nothing is saved, so the next run asks again.
    pub incomplete: bool,
}

/// Puts the counts of the sessions on `line` and returns the ids of the groups the verifying session refused.
pub fn count_judgement(line: &mut Line, judged: &mut Judged, from_file: bool) -> BTreeSet<String> {
    line.groups = match judged.proposal.get("groups") {
        Some(PyValue::List(raw)) => raw.len(),
        _ => 0,
    };
    line.proposed = judged.proposed.len();
    line.verified = judged.kept.len();
    line.dropped = judged.reasons.len();
    let verdicts = &judged.verdicts;
    // a proposed group the verifying session did not answer is neither applied nor marked: ask again
    let unanswered = !from_file
        && judged
            .proposed
            .iter()
            .zip(1..)
            .any(|(g, n)| !judged.kept.contains(g) && !has_verdict(verdicts, n));
    judged.incomplete |= unanswered;
    if judged.incomplete {
        line.dropped += judged.vreasons.len();
    }
    judged
        .proposed
        .iter()
        .zip(1..)
        .filter(|(g, n)| !judged.kept.contains(g) && refused_by_verdict(verdicts, *n))
        .flat_map(|(g, _)| g.ids.iter().cloned())
        .collect()
}

/// `_write_plan`: what a dry run writes to `--out`.
#[must_use]
pub fn plan_report(judged: &Judged, lessons: &[Lesson]) -> Pairs {
    let strings = |all: &[String]| PyValue::List(all.iter().cloned().map(PyValue::Str).collect());
    let plan = judged
        .kept
        .iter()
        .map(|g| {
            let acts = planned(&actions(g, lessons))
                .into_iter()
                .map(PyValue::Dict)
                .collect();
            PyValue::Dict(vec![
                ("ids".to_owned(), strings(&g.ids)),
                ("claim".to_owned(), PyValue::Str(g.claim.clone())),
                ("actions".to_owned(), PyValue::List(acts)),
            ])
        })
        .collect();
    [
        ("proposal", judged.proposal.clone()),
        ("dropped", strings(&judged.reasons)),
        ("verdicts", judged.verdicts.clone()),
        ("not_verified", strings(&judged.vreasons)),
        ("plan", PyValue::List(plan)),
    ]
    .map(|(key, value)| (key.to_owned(), value))
    .into()
}

/// `_refusal_marks`: the marks the next run keeps, with the fingerprints the lessons have now (`after`), and the
/// stable keys this run marked. `before` are the lessons the run read and `ids` those of its refused groups.
#[must_use]
pub fn marks_after(
    marks: &Pairs,
    before: &[Lesson],
    after: &[Lesson],
    ids: &BTreeSet<String>,
) -> (Pairs, BTreeSet<String>) {
    let now: Vec<(String, String)> = after
        .iter()
        .map(|x| (stable_key(x), lesson_fingerprint(x)))
        .collect();
    let held: HashMap<&str, &str> = now.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let marked: BTreeSet<String> = before
        .iter()
        .filter(|x| ids.contains(&x.id))
        .map(stable_key)
        .collect();
    let mut kept: Pairs = marks
        .iter()
        .filter(|(k, v)| v.as_text().is_some() && held.contains_key(k.as_str()))
        .cloned()
        .collect();
    for key in &marked {
        let Some(fingerprint) = held.get(key.as_str()) else {
            continue;
        };
        let value = PyValue::Str((*fingerprint).to_owned());
        match kept.iter_mut().find(|(known, _)| known == key) {
            Some(slot) => slot.1 = value,
            None => kept.push((key.clone(), value)),
        }
    }
    (kept, marked)
}

fn retries_so_far(seen: &Pairs, before: &str) -> i128 {
    let Some(old @ PyValue::Dict(_)) = entry(seen, "retry") else {
        return 0;
    };
    if old.get("fingerprint").and_then(PyValue::as_text) != Some(before) {
        return 0;
    }
    match old.get("count") {
        Some(PyValue::Bool(flag)) => i128::from(*flag),
        other => other.and_then(PyValue::as_int).unwrap_or(0),
    }
}

/// What a run ends with: its failures and the fingerprints of its lessons before and after its own writes.
#[derive(Debug, Clone, Copy)]
pub struct Ending<'a> {
    pub failing: bool,
    pub from_file: bool,
    pub before: &'a str,
    pub after: &'a str,
}

/// `_next_state`: the fingerprint or retry entry for `seen.json`, and whether the run gives up on these lessons.
#[must_use]
pub fn next_state(seen: &Pairs, end: Ending<'_>) -> (Pairs, bool) {
    let fingerprint = |value: &str| ("fingerprint".to_owned(), PyValue::Str(value.to_owned()));
    let kept = |key: &str| {
        entry(seen, key)
            .map(|v| (key.to_owned(), v.clone()))
            .into_iter()
            .collect()
    };
    match (end.failing, end.from_file) {
        (true, false) => {
            let count = retries_so_far(seen, end.before).saturating_add(1);
            if count >= MAX_RETRIES {
                return (vec![fingerprint(end.after)], true);
            }
            let retry = PyValue::Dict(vec![
                fingerprint(end.after),
                ("count".to_owned(), PyValue::Int(count)),
            ]);
            (vec![("retry".to_owned(), retry)], false)
        }
        // a reviewed file starts no session and leaves the bound alone
        (true, true) => match entry(seen, "retry") {
            Some(PyValue::Dict(_)) => (kept("retry"), false),
            _ => (Vec::new(), false),
        },
        (false, false) => (vec![fingerprint(end.after)], false),
        // a reviewed file never tells the model's pass that the lessons were seen
        (false, true) => (kept("fingerprint"), false),
    }
}

#[cfg(test)]
mod tests {
    use super::{Ending, Pairs, next_state, skip_reason};
    use crate::py::json::value::{PyValue, parse_value};

    fn pairs(text: &str) -> Pairs {
        match parse_value(text) {
            Ok(Some(PyValue::Dict(found))) => found,
            other => panic!("{other:?}"),
        }
    }

    fn state(seen: &str, failing: bool, from_file: bool) -> (String, bool) {
        let end = Ending {
            failing,
            from_file,
            before: "b",
            after: "a",
        };
        let (found, gave_up) = next_state(&pairs(seen), end);
        (
            PyValue::Dict(found).dumps(crate::py::json::Mode::Utf8),
            gave_up,
        )
    }

    #[test]
    fn a_failing_run_retries_once_then_gives_up_and_a_reviewed_file_saves_no_fingerprint() {
        let retry = r#"{"retry": {"fingerprint": "a", "count": 1}}"#;
        assert_eq!(state("{}", true, false), (retry.to_owned(), false));
        let second = r#"{"retry": {"fingerprint": "b", "count": 1}}"#;
        assert_eq!(
            state(second, true, false),
            (r#"{"fingerprint": "a"}"#.to_owned(), true)
        );
        assert_eq!(state(second, true, true), (second.to_owned(), false));
        assert_eq!(state("{}", false, true), ("{}".to_owned(), false));
        assert_eq!(
            state(r#"{"fingerprint": "old"}"#, false, true),
            (r#"{"fingerprint": "old"}"#.to_owned(), false)
        );
        assert_eq!(
            state(second, false, false),
            (r#"{"fingerprint": "a"}"#.to_owned(), false)
        );
    }

    #[test]
    fn only_a_model_run_skips_on_the_saved_fingerprint() {
        let seen = pairs(r#"{"fingerprint": "f"}"#);
        assert_eq!(skip_reason(0, false, &seen, "f"), Some("no lessons"));
        assert_eq!(skip_reason(1, false, &seen, "f"), Some("nothing new"));
        assert_eq!(skip_reason(1, true, &seen, "f"), None);
        assert_eq!(skip_reason(1, false, &seen, "g"), None);
    }
}
