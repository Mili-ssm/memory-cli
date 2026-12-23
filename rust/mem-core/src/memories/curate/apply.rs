//! `mem curate apply --safe` (`commands/curate.py`: `_parse_actions`, `_curate_apply`, `_curate_run_action`,
//! `_safe_merge`): action lines, each run only when the code can prove it safe.
//!
//! Native: a `merge m:KEEP m:DROP` of two active memories of one scope with equal claims (`mem_core::memories::merge`,
//! never `--force`), an `attach NOTE s:H#SECTION` the part's `Sources:` line links (judged and run by the caller's
//! [`Attach`], which knows the notes), and every other verb, which is `left` as "not a safe action". The whole call
//! is handed over for a merge Python words with the same handle twice, a record this port does not write back, and a
//! note or part this port does not read as Python does. Every line is decided against the store as it is before the
//! first write, and the write lock is probed once before it (a lock that cannot be taken is a deferral; a busy one
//! is not, see below), so a deferral writes nothing. A line that comes after an applied line of its own verb is
//! decided again when its turn comes, because Python decides it on the store the earlier line left (two merges
//! naming one memory, two attaches of one note). Each merge then runs through `merge`, which takes the lock and decides again under it, as
//! Python does per line (`cmd_merge` is `@write_lock.locked`; a busy lock leaves that line with Python's wording).
//!
//! Residual race: another writer may change the store or the lock between the probe or the decisions and a later
//! line. After the first write the call can no longer be handed over (Python would run line 1 again), so a later
//! line that defers is printed as `left` with the deferral's reason instead of Python's exact answer.

use super::Call;
use crate::memories::command::act::Call as HandleCall;
use crate::memories::command::refuse_unreachable;
use crate::memories::merge::{curate_pair, merge, merge_decided};
use crate::memories::{Memory, Outcome, done};
use crate::platform::write_lock::{self, LockError};
use crate::py;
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

/// What one line comes to once decided: left for a reason, or an action that will run.
enum Verdict {
    Left(String),
    Merge,
    Attach,
}

/// The notes side of `_safe_attach`, supplied by the caller (the notes sit above the memories).
pub trait Attach {
    /// `_safe_attach` before it attaches: why the note is left, `None` when it will be attached; a deferral, before
    /// anything is written, for what this port does not judge as Python does.
    ///
    /// # Errors
    /// The [`Outcome::Defer`].
    fn judge(&self, note: &str, target: &str) -> Result<Option<String>, Outcome>;

    /// `edit._attach`: the answer of the command (`Done` with a non-zero code is a refusal).
    fn run(&self, note: &str, target: &str) -> Outcome;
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

/// The deferral when the write lock cannot be taken at all, before anything is written. A busy lock is no
/// deferral: Python leaves each merge line with the busy wording, and `merge` does the same.
fn lock_probe(call: &Call) -> Result<(), Outcome> {
    match write_lock::held_in_state(call.env, Some(Duration::ZERO), || ()) {
        Ok(()) | Err(LockError::Busy(_)) => Ok(()),
        Err(LockError::Io(_) | LockError::NoStateFolder) => {
            Err(refuse_unreachable(
                "the write lock cannot be taken: check that the state folder can be written",
            ))
        }
    }
}

/// The verdict of a line against the store as it is now: `Err` is a deferral.
fn decide(call: &Call, attach: &dyn Attach, action: &Action) -> Result<Verdict, Outcome> {
    let words = &action.words;
    match words[0].as_str() {
        "merge" => decide_merge(call, &words[1], &words[2]),
        "attach" => Ok(match attach.judge(&words[1], &words[2])? {
            Some(why) => Verdict::Left(why),
            None => Verdict::Attach,
        }),
        verb => Ok(Verdict::Left(format!("not a safe action ({verb})"))),
    }
}

/// What a line that runs comes to: `None` when it ran, else why it was left.
///
/// # Errors
/// The deferral of a line that comes before any write.
fn run_line(
    call: &Call,
    attach: &dyn Attach,
    action: &Action,
    verdict: &Verdict,
    wrote: bool,
) -> Result<Option<String>, Outcome> {
    let words = &action.words;
    let (outcome, default) = match verdict {
        Verdict::Left(why) => return Ok(Some(why.clone())),
        Verdict::Merge => (
            merge(&handle_call(call, &words[1]), &words[2], false),
            "the merge was refused",
        ),
        Verdict::Attach => (attach.run(&words[1], &words[2]), "the attach was refused"),
    };
    match outcome {
        Outcome::Done { code: 0, .. } => Ok(None),
        Outcome::Done { stderr, .. } => Ok(Some(last_error(&stderr, default))),
        Outcome::Defer(why) if wrote => Ok(Some(format!("not run: {}", why.why))),
        deferral @ Outcome::Defer(_) => Err(deferral),
    }
}

/// `_curate_apply` for the parsed lines: what it prints on stdout. A deferral writes nothing.
#[must_use]
pub fn apply_safe(call: &Call, attach: &dyn Attach, actions: &[Action]) -> Outcome {
    let mut verdicts = Vec::new();
    for action in actions {
        match decide(call, attach, action) {
            Ok(verdict) => verdicts.push(verdict),
            Err(deferral) => return deferral,
        }
    }
    if verdicts.iter().any(|v| matches!(v, Verdict::Merge))
        && let Err(deferral) = lock_probe(call)
    {
        return deferral;
    }
    let (mut printed, mut applied, mut left) = (Vec::new(), 0, 0);
    let mut ran: Vec<&str> = Vec::new();
    for (action, mut verdict) in actions.iter().zip(verdicts) {
        let verb = action.words[0].as_str();
        if ran.contains(&verb) {
            // the store is no longer the one the line was decided on
            verdict = match decide(call, attach, action) {
                Ok(verdict) => verdict,
                Err(Outcome::Defer(why)) => Verdict::Left(format!("not run: {}", why.why)),
                Err(done) => return done,
            };
        }
        let line = match run_line(call, attach, action, &verdict, !ran.is_empty()) {
            Ok(line) => line,
            Err(deferral) => return deferral,
        };
        // a merge or attach that ran may have written even when it failed (the log, the dropped memory): from here
        // on a deferral would make Python run the lines already applied again, so it becomes this line's `left`
        if matches!(verdict, Verdict::Merge | Verdict::Attach) && !ran.contains(&verb) {
            ran.push(verb);
        }
        match line {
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
