//! `mem note confirm NOTE --fact --source --quote` and `mem note dispute NOTE (--fact --source --quote | --clear)`
//! (`commands/edit.py` `cmd_note_mark`): a source's verdict on a knowledge note: an evidence line, or the
//! `disputed` field, written through the undo log of `note edit` (`note_edit.rs`).
//!
//! The decisions come first and any of them can hand the call to Python: the texts and their scans, the note, its
//! new text, the files the write needs. A refusal Python words before it writes is answered here (exit 2; a
//! secret or a hard term 4, a soft term 5). The forbidden-terms list is made as Python's scan makes it, before the
//! note is looked at. Python takes no write lock for this command. An `http(s)` URL this port does not read as
//! `urlsplit` does (non-ASCII, a bracket, a space) goes to Python.

use super::meta::get;
use super::note_edit::{self, Prepared, Snapshot, refusal, set_field as set};
use super::resolve::handle;
use crate::config::Env;
use crate::files;
use crate::memories::{
    Outcome, defer_byte_exact, defer_unported, done, screen_refusing, writable_store,
};
use crate::py;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// Which verb.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    Confirm,
    Dispute,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Confirm => "confirm",
            Verb::Dispute => "dispute",
        }
    }
}

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub note: &'a str,
    pub verb: Verb,
    /// `--fact`, `--source`, `--quote`; `None` for `dispute --clear`.
    pub texts: Option<(&'a str, &'a str, &'a str)>,
    pub approved: bool,
    pub today: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

/// The fact, the source and the quote, white space collapsed.
type Marks = (String, String, String);

/// The netloc `urlsplit` finds in an `http(s)://` URL; `None` for a URL that is none; `Err` for a text this port
/// does not read as `urlsplit` does.
fn netloc(source: &str) -> Result<Option<&str>, ()> {
    if !source.chars().all(|c| c.is_ascii_graphic()) || source.contains(['[', ']']) {
        return Err(());
    }
    let Some(rest) = source
        .strip_prefix("https://")
        .or_else(|| source.strip_prefix("http://"))
    else {
        return Ok(None);
    };
    Ok(Some(
        &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())],
    ))
}

/// `_source_mark`: the texts of a confirm or dispute, white space collapsed; the refusal when one is empty or the
/// source is no URL.
fn source_mark(fact: &str, source: &str, quote: &str) -> Result<Marks, Outcome> {
    let (fact, source, quote) = (py::squash(fact), py::squash(source), py::squash(quote));
    if fact.is_empty() || quote.is_empty() {
        return Err(refusal("the fact and the quote must not be empty"));
    }
    match netloc(&source) {
        Err(()) => defer_byte_exact("a source URL Python splits in its own way"),
        Ok(Some(host)) if !host.is_empty() => Ok((fact, source, quote)),
        Ok(_) => Err(refusal("the source must be an http(s) URL")),
    }
}

/// `_evidence_line`: `text` with `line` appended to its `## Evidence` section (added at the end when the note has
/// none); the refusal when the heading is repeated or only stands in code.
fn with_evidence(text: &str, line: &str) -> Result<String, Outcome> {
    let has_heading = text.split('\n').any(|row| {
        row.strip_prefix("## Evidence")
            .is_some_and(|rest| rest.chars().all(|c| c == ' ' || c == '\t'))
    });
    if !has_heading {
        return Ok(format!(
            "{}\n\n## Evidence\n\n{line}\n",
            text.trim_end_matches('\n')
        ));
    }
    let (mut lines, head, end) = note_edit::section_span(text, "Evidence")?;
    let last = (head + 1..end)
        .rfind(|&at| !py::strip(lines[at]).is_empty())
        .unwrap_or(head);
    lines.insert(last + 1, line);
    if last == head {
        lines.insert(last + 1, "");
    }
    Ok(lines.join("\n"))
}

/// `yaml.safe_dump` sorts the keys of a mapping.
fn sorted(item: &Value) -> Value {
    match item {
        Value::Map(pairs) => {
            let mut pairs = pairs.clone();
            pairs.sort_by(|(a, _), (b, _)| match (a, b) {
                (Value::Str(a), Value::Str(b)) => a.cmp(b),
                _ => std::cmp::Ordering::Equal,
            });
            Value::Map(pairs)
        }
        other => other.clone(),
    }
}

fn text_field(key: &str, value: &str) -> (Value, Value) {
    (Value::Str(key.to_owned()), Value::Str(value.to_owned()))
}

/// The entries of a `disputed` field already there. A list that holds anything but text pairs is refused: Python
/// would keep the stray entries beside the new one, and the note would then fail `mem check`.
fn disputes_of(rel: &str, meta: &Value) -> Result<Vec<Value>, Outcome> {
    match get(meta, "disputed") {
        Some(Value::List(items)) => {
            let plain = items.iter().all(|item| match item {
                Value::Map(pairs) => pairs
                    .iter()
                    .all(|(key, value)| matches!((key, value), (Value::Str(_), Value::Str(_)))),
                _ => false,
            });
            if plain {
                Ok(items.iter().map(sorted).collect())
            } else {
                Err(refusal(&format!(
                    "{rel}: its disputed field holds entries that are not date, fact, source and quote texts; correct it with mem note edit first"
                )))
            }
        }
        // `disputed if isinstance(disputed, list) else []`
        _ => Ok(Vec::new()),
    }
}

/// Why [`decide`] gives no plan.
enum Stop {
    /// An answer Python gives too (a refusal, or a hand-over): it makes the forbidden-terms list first.
    Python(Outcome),
    /// A refusal only the native command makes, where Python would write: nothing at all is written.
    Declined(Outcome),
}

impl From<Outcome> for Stop {
    fn from(outcome: Outcome) -> Self {
        Self::Python(outcome)
    }
}

/// `_note_mark_text`: the note's text with the evidence line of a confirm, the dispute of a dispute, or no
/// dispute for `--clear`.
fn mark_text(
    snap: &Snapshot,
    verb: Verb,
    marks: Option<&Marks>,
    today: &str,
) -> Result<String, Stop> {
    let Some((fact, source, quote)) = marks else {
        // `if not snap.meta.get("disputed")`
        return match get(&snap.meta, "disputed") {
            None | Some(Value::Null) => Err(not_disputed(&snap.rel).into()),
            Some(Value::List(items)) if items.is_empty() => Err(not_disputed(&snap.rel).into()),
            Some(Value::Map(pairs)) if pairs.is_empty() => Err(not_disputed(&snap.rel).into()),
            Some(Value::Str(text)) if text.is_empty() => Err(not_disputed(&snap.rel).into()),
            Some(Value::List(_) | Value::Map(_) | Value::Str(_)) => {
                set(&snap.text, "disputed", None).map_err(Stop::from)
            }
            Some(_) => {
                defer_unported("a disputed field Python reads in its own way").map_err(Stop::from)
            }
        };
    };
    if verb == Verb::Confirm {
        let host = netloc(source).ok().flatten().unwrap_or_default();
        let line = format!("- {today} confirmed: {fact} \"{quote}\" ([{host}]({source}))");
        return with_evidence(&snap.text, &line).map_err(Stop::from);
    }
    let mut disputes = disputes_of(&snap.rel, &snap.meta).map_err(Stop::Declined)?;
    disputes.push(Value::Map(vec![
        text_field("date", today),
        text_field("fact", fact),
        text_field("quote", quote),
        text_field("source", source),
    ]));
    set(&snap.text, "disputed", Some(&Value::List(disputes))).map_err(Stop::from)
}

fn not_disputed(rel: &str) -> Outcome {
    refusal(&format!("{rel} is not disputed"))
}

/// Everything the write needs, decided.
struct Plan {
    root: PathBuf,
    snap: Snapshot,
    new: String,
    prepared: Prepared,
}

/// The decisions: the plan the write follows, or the answer (a refusal, or a hand-over to Python).
fn decide(call: &Request, store: &Path, marks: Option<&Marks>) -> Result<Plan, Stop> {
    let Ok(root) = files::real_path(store) else {
        return defer_unported("a store Python resolves differently").map_err(Stop::from);
    };
    if files::stat_raises(&root) {
        return defer_byte_exact("a stat Python raises on").map_err(Stop::from);
    }
    let (path, rel) = note_edit::locate(&root, call.note)?;
    if !rel.starts_with("knowledge/") {
        return Err(refusal(&format!(
            "{rel} is not a knowledge note: only a knowledge note carries evidence and can be disputed"
        ))
        .into());
    }
    let snap = note_edit::snapshot(&root, &path, &rel)?;
    let mut new = mark_text(&snap, call.verb, marks, call.today)?;
    if get(&snap.meta, "updated").is_some() {
        new = set(&new, "updated", Some(&Value::Str(call.today.to_owned())))?;
    }
    let prepared = note_edit::prepare(&root, &snap, call.new_group)?;
    Ok(Plan {
        root,
        snap,
        new,
        prepared,
    })
}

/// The side effects in Python's order and what the command then says.
fn write_and_report(call: &Request, plan: &Plan) -> Outcome {
    if let Err(outcome) = note_edit::commit(&plan.root, &plan.snap, &plan.new, &plan.prepared) {
        return outcome;
    }
    usage::log_usage(
        Some(&plan.root),
        &[
            ("cmd", Json::Str("note".to_owned())),
            ("action", Json::Str(call.verb.word().to_owned())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    let verdict = match (call.verb, call.texts) {
        (Verb::Dispute, None) => "cleared the dispute",
        (Verb::Confirm, _) => "confirmed",
        (Verb::Dispute, Some(_)) => "disputed",
    };
    done(
        format!("{}\t{verdict}\n", handle(&plan.snap.rel)),
        String::new(),
        0,
    )
}

/// Runs `mem note confirm | dispute`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn mark_note(call: &Request) -> Outcome {
    let store = match writable_store(call.store) {
        Ok(store) => store,
        Err(outcome) => return outcome,
    };
    let marks = match call.texts {
        Some((fact, source, quote)) => match source_mark(fact, source, quote) {
            Ok(marks) => Some(marks),
            Err(outcome) => return outcome,
        },
        None => None,
    };
    let screened = match &marks {
        Some((fact, source, quote)) => {
            let texts = [fact.as_str(), source.as_str(), quote.as_str()];
            match screen_refusing(call.env, (&texts, &texts), "note", true, call.approved) {
                Ok(screened) => Some(screened),
                Err(outcome) => return outcome,
            }
        }
        None => None,
    };
    let decision = decide(call, store, marks.as_ref());
    // Python makes the forbidden-terms list in its scan, before it looks at the note; a refusal of ours alone writes
    // nothing, the list included.
    if !matches!(
        decision,
        Err(Stop::Python(Outcome::Defer(_)) | Stop::Declined(_))
    ) && let Some(screened) = screened
        && let Err(outcome) = screened.make_list()
    {
        return outcome;
    }
    match decision {
        Ok(plan) => write_and_report(call, &plan),
        Err(Stop::Python(outcome) | Stop::Declined(outcome)) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::{netloc, with_evidence};

    const NOTE: &str =
        "---\nclaim: x\n---\n\n## Claim\n\nx.\n\n## Evidence\n\n- old\n\n## Next\n\ny\n";

    #[test]
    fn a_line_goes_after_the_last_text_line_of_the_evidence_section() {
        let text = with_evidence(NOTE, "- new").expect("written");
        assert!(text.contains("- old\n- new\n\n## Next"), "{text}");
    }

    #[test]
    fn an_empty_section_gets_a_blank_line_before_the_line_and_a_note_without_one_gets_the_section()
    {
        let empty = NOTE.replace("- old\n", "");
        assert!(
            with_evidence(&empty, "- new")
                .expect("written")
                .contains("## Evidence\n\n- new\n")
        );
        let none = "---\nclaim: x\n---\n\nbody\n\n\n";
        assert_eq!(
            with_evidence(none, "- new").expect("written"),
            "---\nclaim: x\n---\n\nbody\n\n## Evidence\n\n- new\n"
        );
    }

    #[test]
    fn the_host_is_the_text_up_to_the_first_delimiter_and_other_texts_are_not_judged() {
        assert_eq!(netloc("https://a.org:80/x?y"), Ok(Some("a.org:80")));
        assert_eq!(netloc("http://a.org#f"), Ok(Some("a.org")));
        assert_eq!(netloc("ftp://a.org"), Ok(None));
        assert_eq!(netloc("https://[::1]/"), Err(()));
        assert_eq!(netloc("https://é.org"), Err(()));
    }
}
