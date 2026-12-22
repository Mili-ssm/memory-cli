//! The pure half of applying kept candidates (`capture/apply.py`): the `mem` command lines and how a `mem` answer
//! reads as an outcome. Running `mem` (one child per candidate, with its timeout) stays with the caller.
//!
//! A lone surrogate of a model's text becomes `?` in what `mem` is given, as Python's `_clean` makes it. The JSON reader
//! has made U+FFFD of it by then, and `mem` hands a text with that character over, so every U+FFFD is replaced.

use super::parts::outcome;
use super::validate::Kept;
use crate::memories::Memory;
use crate::py::{splitlines, strip};

/// `bin/mem`: this session already counted, or the claim is already recorded.
pub const MEM_EXIT_COUNTED: i32 = 3;
/// `bin/mem`: the claim holds a secret.
pub const MEM_EXIT_SECRET: i32 = 4;
/// `bin/mem`: the write lock stayed held after its retries (`write_lock.BUSY_EXIT`).
pub const MEM_EXIT_BUSY: i32 = 6;
/// The reason when `mem` could not be run at all.
pub const COULD_NOT_RUN: &str = "mem could not run";

/// `(outcome, handle, reason)` of one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub outcome: &'static str,
    pub handle: Option<String>,
    pub reason: Option<String>,
}

fn skipped(handle: Option<String>, reason: impl Into<String>) -> Applied {
    Applied {
        outcome: "skipped",
        handle,
        reason: Some(reason.into()),
    }
}

fn done(outcome: &'static str, handle: Option<String>) -> Applied {
    Applied {
        outcome,
        handle,
        reason: None,
    }
}

/// Why a candidate is skipped before any `mem` call, else `None`. A `g:` link needs a project that is not under a
/// temporary folder (`temporary`) and a record that is still an active transcript one; a `m:` link needs a memory of
/// this project. The memories are read only for the link that asks for them.
pub fn skip_reason(
    item: &Kept,
    temporary: impl FnOnce() -> bool,
    global: impl FnOnce() -> Vec<Memory>,
    project: impl FnOnce() -> Vec<Memory>,
) -> Option<&'static str> {
    let linked = item.same_as.as_deref().filter(|s| !s.is_empty())?;
    if let Some(handle) = linked.strip_prefix("g:") {
        if temporary() {
            return Some("a temporary project");
        }
        let still = global()
            .iter()
            .any(|m| m.handle == handle && m.origin == Some("transcript") && m.status == "active");
        return (!still).then_some("not a global memory any more");
    }
    let ours = project()
        .iter()
        .any(|m| linked.strip_prefix("m:") == Some(&m.handle));
    (!ours).then_some("not a memory of this project any more")
}

/// A candidate skipped for `reason` without a `mem` call.
#[must_use]
pub fn not_applied(reason: &str) -> Applied {
    skipped(None, reason)
}

/// `_seen_on`: the `--seen-on` argument for the day a session ended, when known.
#[must_use]
pub fn seen_on(day: Option<&str>) -> Vec<String> {
    day.filter(|d| !d.is_empty())
        .map(|d| format!("--seen-on={d}"))
        .into_iter()
        .collect()
}

/// `_clean`: a character that was lost reads as `?`.
fn clean(text: &str) -> String {
    text.replace('\u{fffd}', "?")
}

fn with_mem(mem: &[String], rest: Vec<String>) -> Vec<String> {
    let rest = rest.into_iter().map(|word| clean(&word));
    mem.iter().cloned().chain(rest).collect()
}

/// The `mem confirm` of one more sighting of a project memory (`item.same_as`).
#[must_use]
pub fn confirm_cmd(mem: &[String], item: &Kept, session: &str, day: Option<&str>) -> Vec<String> {
    let mut rest = vec![
        "confirm".to_owned(),
        item.same_as.clone().unwrap_or_default(),
        format!("--source={session}"),
        format!("--note=Seen again ({}): “{}”", item.signal, item.evidence),
        format!("--outcome={}", outcome(&item.signal)),
    ];
    rest.extend(seen_on(day));
    with_mem(mem, rest)
}

/// The `mem confirm --global` of one more sighting of a global record: `source` is the project's sighting entry
/// (`records.sighting_entry(session, project_key)`). The note never holds the evidence: text of a transcript must
/// not reach the global scope.
#[must_use]
pub fn global_confirm_cmd(
    mem: &[String],
    item: &Kept,
    source: &str,
    day: Option<&str>,
) -> Vec<String> {
    let same_as = item.same_as.as_deref().unwrap_or_default();
    let mut rest = vec![
        "confirm".to_owned(),
        format!("m:{}", same_as.get(2..).unwrap_or_default()),
        "--global".to_owned(),
        format!("--source={source}"),
        format!("--note=Seen again ({}).", item.signal),
        format!("--outcome={}", outcome(&item.signal)),
    ];
    rest.extend(seen_on(day));
    with_mem(mem, rest)
}

/// The `mem remember` command and what it reads on standard input. Text arguments use `--name=value` because a
/// claim may start with `-`.
#[must_use]
pub fn remember_cmd(
    mem: &[String],
    item: &Kept,
    session: &str,
    day: Option<&str>,
) -> (Vec<String>, String) {
    let mut rest = vec![
        "remember".to_owned(),
        format!("--kind={}", item.kind),
        format!("--claim={}", item.claim),
        format!("--context={}", item.context),
        "--origin".to_owned(),
        "transcript".to_owned(),
        "--reach".to_owned(),
        item.reach.clone(),
        "--weight".to_owned(),
        item.weight.clone(),
        format!("--source={session}"),
        "--body-file".to_owned(),
        "-".to_owned(),
        format!("--outcome={}", outcome(&item.signal)),
    ];
    rest.extend(seen_on(day));
    let body = format!(
        "Signal: {}\nForm: {}\nEvidence: “{}”\n",
        item.signal, item.form, item.evidence
    );
    (with_mem(mem, rest), clean(&body))
}

/// Why a `mem` call that neither wrote nor refused skipped the item; busy after its retries has its own words.
#[must_use]
pub fn failed_reason(code: i32) -> String {
    if code == MEM_EXIT_BUSY {
        "mem busy: the write lock stayed held after retries".to_owned()
    } else {
        format!("mem failed ({code})")
    }
}

/// `mem remember` found the same claim: what it printed first says whether this session counted.
fn already_recorded(item: &Kept, stdout: &str) -> Applied {
    if item.same_as.as_deref().is_some_and(|s| !s.is_empty()) {
        return skipped(None, "this session already counted");
    }
    let first = splitlines(strip(stdout)).into_iter().next().unwrap_or("");
    let (handle, _, verdict) = first
        .split_once('\t')
        .map_or((first, "", ""), |(h, v)| (h, "\t", v));
    match verdict {
        "sighting" | "case" => done("sighting", Some(handle.to_owned())),
        "already counted" => skipped(Some(handle.to_owned()), "this session already counted"),
        _ => skipped(None, "same claim already recorded"),
    }
}

/// How `mem confirm` or `mem remember` ended for one candidate: its exit code and what it printed.
#[must_use]
pub fn mem_result(item: &Kept, code: i32, stdout: &str) -> Applied {
    let handle = stdout
        .starts_with("m:")
        .then(|| strip(stdout.split('\t').next().unwrap_or_default()).to_owned());
    let linked = item.same_as.as_deref().is_some_and(|s| !s.is_empty());
    match code {
        0 => done(if linked { "sighting" } else { "remembered" }, handle),
        MEM_EXIT_COUNTED => already_recorded(item, stdout),
        MEM_EXIT_SECRET => skipped(None, "refused: a secret"),
        _ => skipped(None, failed_reason(code)),
    }
}

/// How the `--global` confirm of a sighting ended; `handle` is the global record's, from `same_as`.
#[must_use]
pub fn global_sighting_result(handle: &str, code: i32) -> Applied {
    match code {
        0 => done("sighting", Some(handle.to_owned())),
        MEM_EXIT_COUNTED => skipped(None, "this session already counted"),
        _ => skipped(None, failed_reason(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Kept, remember_cmd, skip_reason};
    use crate::memories::{Memory, Scope, load_memories};

    fn item(same_as: Option<&str>) -> Kept {
        let text = String::new;
        Kept {
            kind: text(),
            signal: text(),
            reach: text(),
            weight: text(),
            form: text(),
            claim: text(),
            context: text(),
            evidence: text(),
            same_as: same_as.map(str::to_owned),
        }
    }

    fn memories(origin: &str, status: &str) -> Vec<Memory> {
        let dir = tempfile::tempdir().expect("temp dir");
        let text =
            format!("---\nkind: pitfall\nclaim: c\norigin: {origin}\nstatus: {status}\n---\n");
        std::fs::write(dir.path().join("one.md"), text).expect("a memory");
        load_memories(dir.path(), Scope::Global)
    }

    #[test]
    fn a_lost_character_reaches_mem_as_a_question_mark() {
        let lost = Kept {
            claim: "pin it \u{fffd}".to_owned(),
            evidence: "\u{fffd} pin it".to_owned(),
            ..item(None)
        };
        let (words, body) = remember_cmd(&["mem".to_owned()], &lost, "session s", None);
        assert!(words.contains(&"--claim=pin it ?".to_owned()), "{words:?}");
        assert!(body.contains("“? pin it”"), "{body}");
    }

    #[test]
    fn a_link_whose_target_is_gone_or_a_temporary_project_is_skipped() {
        let none = Vec::new;
        let ours = || memories("transcript", "active");
        let of = |same: &str, temporary, global: Vec<Memory>, project: Vec<Memory>| {
            skip_reason(&item(Some(same)), || temporary, || global, || project)
        };
        assert_eq!(skip_reason(&item(None), || true, none, none), None);
        assert_eq!(
            of("g:one", true, ours(), none()),
            Some("a temporary project")
        );
        assert_eq!(of("g:one", false, ours(), none()), None);
        for gone in [
            none(),
            memories("owner", "active"),
            memories("transcript", "refuted"),
        ] {
            assert_eq!(
                of("g:one", false, gone, ours()),
                Some("not a global memory any more")
            );
        }
        assert_eq!(of("m:one", true, none(), ours()), None);
        assert_eq!(
            of("m:two", false, ours(), ours()),
            Some("not a memory of this project any more")
        );
    }
}
