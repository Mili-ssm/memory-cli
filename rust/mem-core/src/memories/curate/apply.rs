//! `mem curate apply --safe` (`commands/curate.py`: `_parse_actions`, `_curate_apply`, `_curate_run_action`,
//! `_safe_merge`): action lines, each run only when the code can prove it safe.
//!
//! Native: a `merge m:KEEP m:DROP` of two active memories of one scope with equal claims (`mem_core::memories::merge`,
//! never `--force`), and every other verb, which is `left` as "not a safe action". An `attach` is still Python's:
//! the whole call is handed over, as is a merge Python words with the same handle twice, a record this port does
//! not write back, and a batch that names one memory in two merges (the second would be decided on the state the
//! first leaves). Every line is decided against the store as it is before the first write, so a deferral writes
//! nothing; each merge then runs through `merge`, which decides again under the write lock.

use super::Call;
use crate::memories::command::act::Call as HandleCall;
use crate::memories::merge::{curate_pair, merge, merge_decided};
use crate::memories::{Memory, Outcome, done};
use crate::py;
use std::collections::HashSet;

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

/// `_curate_merge_refusal`: why two memories must not be merged automatically.
fn merge_refusal(a: &Memory, b: &Memory) -> Option<String> {
    if a.handle == b.handle {
        return Some("the same memory twice".to_owned());
    }
    if a.scope != b.scope {
        return Some("different scopes".to_owned());
    }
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
        .filter(|line| !line.is_empty())
        .next_back()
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

/// `_curate_apply` for the parsed lines: what it prints on stdout. A deferral writes nothing.
#[must_use]
pub fn apply_safe(call: &Call, actions: &[Action]) -> Outcome {
    let mut named = HashSet::new();
    let merges = || actions.iter().filter(|a| a.words[0] == "merge");
    if actions.iter().any(|a| a.words[0] == "attach") {
        return Outcome::unported("an attach action");
    }
    if merges().any(|a| !(1..=2).all(|at| named.insert(name(&a.words[at])))) {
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
    let (mut out, mut applied, mut left) = (String::new(), 0, 0);
    for (action, verdict) in actions.iter().zip(verdicts) {
        let why = match verdict {
            Verdict::Left(why) => Some(why),
            Verdict::Merge => match merge(
                &handle_call(call, &action.words[1]),
                &action.words[2],
                false,
            ) {
                Outcome::Done { code: 0, .. } => None,
                Outcome::Done { stderr, .. } => Some(last_error(&stderr, "the merge was refused")),
                deferral => return deferral,
            },
        };
        match why {
            None => {
                applied += 1;
                out.push_str(&format!("applied\t{}\n", action.line));
            }
            Some(why) => {
                left += 1;
                out.push_str(&format!("left\t{}\t{why}\n", action.line));
            }
        }
    }
    out.push_str(&format!("applied {applied}, left {left}\n"));
    done(out, String::new(), 0)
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
