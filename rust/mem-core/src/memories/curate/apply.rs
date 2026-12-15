//! `mem curate apply --safe` (`commands/curate.py`: `_parse_actions`, `_curate_apply`, `_curate_run_action`,
//! `_safe_merge`): action lines, each run only when the code can prove it safe.
//!
//! Native: a `merge m:KEEP m:DROP` of two active memories of one scope with equal claims (`mem_core::memories::merge`,
//! never `--force`), and every other verb, which is `left` as "not a safe action". An `attach` is still Python's:
//! the whole call is handed over, as is a merge Python words with the same handle twice, a record this port does
//! not write back, and a batch that names one memory in two merges (the second would be decided on the state the
//! first leaves). Every line is decided against the store as it is before the first write, and the write lock is
//! probed once before it (a lock that cannot be taken is a deferral; a busy one is not, see below), so a deferral
//! writes nothing. Each merge then runs through `merge`, which takes the lock and decides again under it, as
//! Python does per line (`cmd_merge` is `@write_lock.locked`; a busy lock leaves that line with Python's wording).
//!
//! Residual race: another writer may change the store or the lock between the probe or the decisions and a later
//! line. After the first write the call can no longer be handed over (Python would run line 1 again), so a later
//! line that defers is printed as `left` with the deferral's reason instead of Python's exact answer.

use super::Call;
use crate::memories::command::act::Call as HandleCall;
use crate::memories::merge::{curate_pair, merge, merge_decided};
use crate::memories::{Memory, Outcome, done};
use crate::platform::write_lock::{self, LockError};
use crate::py;
use std::collections::HashSet;
use std::time::Duration;

/// One action line: the words joined by single spaces (what is printed) and the words.
#[derive(Debug, PartialEq, Eq)]
pub struct Action {
    pub line: String,
    pub words: Vec<String>,
}

/// The words `merge` and `attach` lines take after the verb.
const LINE_WORDS: usize = 3;

/// `_parse_actions`: blank lines and `#` comments dropped. The `Err` is the text of Python's `ValueError`: a known
/// verb with the wrong number of words.
///
/// # Errors
/// The first malformed line.
pub fn parse_actions(text: &str) -> Result<Vec<Action>, String> {
    let mut actions = Vec::new();
    for raw in py::splitlines(text) {
        let line = py::strip(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = line.split(py::is_space).filter(|w| !w.is_empty()).collect();
        if words[0] == "merge" && words.len() != LINE_WORDS {
            return Err(format!("malformed line (merge m:<keep> m:<drop>): {line}"));
        }
        if words[0] == "attach" && words.len() != LINE_WORDS {
            return Err(format!(
                "malformed line (attach <note> s:<h>#<section>): {line}"
            ));
        }
        actions.push(Action {
            line: words.join(" "),
            words: words.iter().map(|w| (*w).to_owned()).collect(),
        });
    }
    Ok(actions)
}

/// What one line comes to once decided: left for a reason, or a merge that will run.
enum Verdict {
    Left(String),
    Merge,
}

/// `_curate_merge_refusal`: why two memories must not be merged automatically. Its "the same memory twice" and
/// "different scopes" never reach here: `curate_pair` defers the first and refuses the second in `_memory_of`'s words.
fn merge_refusal(a: &Memory, b: &Memory) -> Option<String> {
    for m in [a, b] {
        if m.status != "active" || m.superseded_by.is_some() {
            return Some(format!("m:{} is {}", m.handle, m.status));
        }
    }
    let key = |claim: &str| {
        py::squash(&claim.to_lowercase())
            .trim_end_matches([' ', '.', ',', ';', ':', '!', '?'])
            .to_owned()
    };
    (key(&a.claim) != key(&b.claim)).then(|| "the claims are not equal".to_owned())
}

/// `_last_error`: the last non-blank line of what a command printed on stderr, without its `mem: `.
fn last_error(stderr: &str, default: &str) -> String {
    stderr
        .lines()
        .map(|line| py::strip(line.strip_prefix("mem: ").unwrap_or(line)).to_owned())
        .rfind(|line| !line.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn handle_call<'a>(call: &Call<'a>, handle: &'a str) -> HandleCall<'a> {
    HandleCall {
        env: call.env,
        cwd: call.cwd,
        store: call.store,
        handle,
        is_global: false,
        because: None,
        approved: false,
        today: call.today,
        sandboxed: call.sandboxed,
    }
}

/// The part of `_safe_merge` before the merge: `Left` with Python's reason, `Merge` when it will run.
fn decide_merge(call: &Call, keep: &str, drop: &str) -> Result<Verdict, Outcome> {
    let at = handle_call(call, keep);
    let (first, second) = match curate_pair(&at, drop) {
        Ok(pair) => pair,
        Err(Outcome::Done { stderr, .. }) => {
            return Ok(Verdict::Left(last_error(&stderr, "memories not found")));
        }
        Err(deferral) => return Err(deferral),
    };
    if let Some(why) = merge_refusal(&first, &second) {
        return Ok(Verdict::Left(why));
    }
    match merge_decided(&at, drop) {
        Ok(()) => Ok(Verdict::Merge),
        Err(Outcome::Done { stderr, .. }) => {
            Ok(Verdict::Left(last_error(&stderr, "the merge was refused")))
        }
        Err(deferral) => Err(deferral),
    }
}

/// The name of a handle as typed, without `m:`.
fn name(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

/// Whether no memory is named by two of the merge lines (a line's own two handles included).
fn merges_name_distinct_memories(actions: &[Action]) -> bool {
    let mut named = HashSet::new();
    actions.iter().filter(|a| a.words[0] == "merge").all(|a| {
        [&a.words[1], &a.words[2]]
            .iter()
            .all(|h| named.insert(name(h)))
    })
}

/// The deferral when the write lock cannot be taken at all, before anything is written. A busy lock is no
/// deferral: Python leaves each merge line with the busy wording, and `merge` does the same.
fn lock_probe(call: &Call) -> Result<(), Outcome> {
    match write_lock::held_in_state(call.env, Some(Duration::ZERO), || ()) {
        Ok(()) | Err(LockError::Busy(_)) => Ok(()),
        Err(LockError::Io(_) | LockError::NoStateFolder) => {
            Err(Outcome::unported("the write lock cannot be taken"))
        }
    }
}

/// `_curate_apply` for the parsed lines: what it prints on stdout. A deferral writes nothing.
#[must_use]
pub fn apply_safe(call: &Call, actions: &[Action]) -> Outcome {
    if actions.iter().any(|a| a.words[0] == "attach") {
        return Outcome::unported("an attach action");
    }
    if !merges_name_distinct_memories(actions) {
        return Outcome::unported("two merge actions naming one memory");
    }
    let mut verdicts = Vec::new();
    for action in actions {
        verdicts.push(if action.words[0] == "merge" {
            match decide_merge(call, &action.words[1], &action.words[2]) {
                Ok(verdict) => verdict,
                Err(deferral) => return deferral,
            }
        } else {
            Verdict::Left(format!("not a safe action ({})", action.words[0]))
        });
    }
    if verdicts.iter().any(|v| matches!(v, Verdict::Merge))
        && let Err(deferral) = lock_probe(call)
    {
        return deferral;
    }
    let (mut printed, mut applied, mut left) = (Vec::new(), 0, 0);
    let mut wrote = false;
    for (action, verdict) in actions.iter().zip(verdicts) {
        let why = match verdict {
            Verdict::Left(why) => Some(why),
            Verdict::Merge => match merge(
                &handle_call(call, &action.words[1]),
                &action.words[2],
                false,
            ) {
                Outcome::Done { code: 0, .. } => {
                    wrote = true;
                    None
                }
                Outcome::Done { stderr, .. } => Some(last_error(&stderr, "the merge was refused")),
                Outcome::Defer(why) if wrote => Some(format!("not run: {}", why.why)),
                deferral @ Outcome::Defer(_) => return deferral,
            },
        };
        match why {
            None => {
                applied += 1;
                printed.push(format!("applied\t{}", action.line));
            }
            Some(why) => {
                left += 1;
                printed.push(format!("left\t{}\t{why}", action.line));
            }
        }
    }
    printed.push(format!("applied {applied}, left {left}"));
    done(printed.join("\n") + "\n", String::new(), 0)
}

#[cfg(test)]
mod tests {
    use super::{last_error, parse_actions};

    #[test]
    fn lines_are_stripped_squashed_and_comments_dropped() {
        let parsed =
            parse_actions("\n# c\n  merge \t a   b \r\n\u{a0}forget\u{2003}x\u{2028}").unwrap();
        let lines: Vec<_> = parsed.iter().map(|a| a.line.as_str()).collect();
        assert_eq!(lines, ["merge a b", "forget x"]);
    }

    #[test]
    fn a_known_verb_with_the_wrong_word_count_is_the_error_of_its_stripped_line() {
        assert_eq!(
            parse_actions("merge a b\n  merge  a  \n"),
            Err("malformed line (merge m:<keep> m:<drop>): merge  a".to_owned())
        );
        assert_eq!(
            parse_actions("attach a b c d"),
            Err("malformed line (attach <note> s:<h>#<section>): attach a b c d".to_owned())
        );
        assert!(parse_actions("forget a").is_ok());
    }

    #[test]
    fn the_reason_is_the_last_printed_line_without_its_prefix() {
        assert_eq!(last_error("mem: one\n\nmem:  two \n\n", "x"), "two");
        assert_eq!(last_error("", "default"), "default");
    }
}
