//! `mem memory edit` (`commands/memory/edit.py::cmd_memory`): replace the claim or the context of a memory, set or
//! remove its short form and topic, switch its loading. The memory, the refusals, the scan of the texts, the undo
//! of a failed write and the order of the effects are the shared handle-based command (`command::act`); here is
//! the pure plan of what changes in the record.
//!
//! Native: `--claim`, `--context`, `--short`, `--user-read`, `--reworded`, `--topic`, `--no-load`,
//! `--index-only`, `--load`, `--shrink`, `--body-file` (a file, or standard input read by the caller) and
//! `--reword-failed`. A written edit of a global record asks its caller for a settle check ([`Edited`]).

use super::command::act::{Call, Command, Effect, Plan, run_with, run_without_registry};
use super::command::scope::Naming;
use super::command::{Outcome, asks_settle_check, defer_unported, done, refuse, run_locked};
use super::model::{ascii_short_problems, short_refusal};
use super::scan::secret_in;
use super::sightings::version_list;
use super::write::CURATION_LOG;
use super::{Memory, valid_short, valid_topic};
use crate::files::body::{Unread, body_text};
use crate::py::{is_space, line_count, squash, word_count};
use crate::yaml::Value;
use std::cell::Cell;

const SHORT_LIMIT: usize = 120;
/// `syntheses.edit.SHRINK_RATIO`: a text with fewer words than this share of the old one is a shrink.
const SHRINK_RATIO: f64 = 0.8;
const MIN_SENTENCE_WORDS: usize = 6;

/// What `mem memory edit` answers.
pub struct Edited {
    pub outcome: Outcome,
    /// The edit was written and asks for a settle check (`asks_settle_check`).
    pub settle_check: bool,
}

const COMMAND: Command = Command {
    name: "memory",
    action: Some("edit"),
    refuses_moved: true,
    takes_approval: true,
    undoes_failure: true,
    naming: Naming::GlobalFlag,
};

/// The switch of `load`: `--no-load`, `--index-only`, `--load`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Never,
    IndexOnly,
    Remove,
}

/// What `mem memory edit` is asked to write; the texts as typed.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch per option of the command line"
)]
pub struct Options<'a> {
    pub claim: Option<&'a str>,
    pub context: Option<&'a str>,
    pub short: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub load: Option<Load>,
    pub user_read: bool,
    pub reworded: bool,
    pub shrink: bool,
    /// `--body-file`: a path, or `-` for standard input.
    pub body_file: Option<&'a str>,
    pub reword_failed: bool,
}

/// The texts of the call after `_memory_edit_inputs` cleaned them: whitespace folded.
struct Cleaned {
    claim: Option<String>,
    context: Option<String>,
    short: Option<String>,
    /// The body file read by `_read_body`, when there is one.
    body: Option<String>,
}

/// `document._links`: the targets of the `[label](target)` links of a text, as `_LINK` finds them.
fn links(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('[').map(|i| at + i) {
        let label = &text[open + 1..];
        let target = label
            .find(']')
            .and_then(|close| label[close + 1..].strip_prefix('('))
            .and_then(|inner| {
                let end = inner.find(|c: char| c == ')' || is_space(c))?;
                (end > 0 && inner[end..].starts_with(')'))
                    .then_some((&inner[..end], inner.len() - end - 1))
            });
        match target {
            Some((link, left)) => {
                found.push(link);
                at = text.len() - left;
            }
            None => at = open + 1,
        }
    }
    found
}

/// `_sentences`: the sentences of at least six words, white space collapsed and lower-cased.
fn sentences(text: &str) -> Vec<String> {
    text.split(['.', '!', '?', '\n'])
        .map(|piece| squash(piece).to_lowercase())
        .filter(|s| s.split(' ').filter(|w| !w.is_empty()).count() >= MIN_SENTENCE_WORDS)
        .collect()
}

/// The sentences of `old` that `new` does not keep, each once.
fn lost_sentences(old: &str, new: &str) -> usize {
    let kept = sentences(new);
    let mut gone: Vec<String> = Vec::new();
    for sentence in sentences(old) {
        if !kept.contains(&sentence) && !gone.contains(&sentence) {
            gone.push(sentence);
        }
    }
    gone.len()
}

/// `_guard_shrink(old, new, sentences=...)`: the refusal of a text that drops over 20 % of the words, a link or,
/// when `by_sentence`, a sentence (a claim is checked without that rule).
fn shrink_refusal(old: &str, new: &str, by_sentence: bool) -> Option<String> {
    let dropped = word_count(old).saturating_sub(word_count(new));
    let kept = links(new);
    let mut lost: Vec<&str> = Vec::new();
    for link in links(old) {
        if !kept.contains(&link) && !lost.contains(&link) {
            lost.push(link);
        }
    }
    let gone = if by_sentence {
        lost_sentences(old, new)
    } else {
        0
    };
    // word counts are far below 2^52: the products are exact
    #[expect(clippy::cast_precision_loss, reason = "a word count is far below 2^52")]
    let shrunk = (word_count(new) as f64) < SHRINK_RATIO * word_count(old) as f64;
    if lost.is_empty() && gone == 0 && !shrunk {
        return None;
    }
    let mut parts = Vec::new();
    if dropped > 0 {
        parts.push(format!("{dropped} words"));
    }
    if gone > 0 {
        parts.push(format!("{gone} sentences"));
    }
    if !lost.is_empty() {
        parts.push(format!("the links {}", lost.join(", ")));
    }
    let tail = parts.pop().unwrap_or_default();
    let what = if parts.is_empty() {
        tail
    } else {
        format!("{} and {tail}", parts.join(", "))
    };
    Some(format!(
        "the new text drops {what}; use --shrink if that is meant."
    ))
}

/// What `_memory_edit_flags_refused` and `_memory_edit_inputs` refuse before any memory is looked up.
fn refused_early(options: &Options) -> Option<String> {
    if options.reworded && (options.short.is_none_or(str::is_empty) || options.user_read) {
        return Some("--reworded goes with a non-empty --short and without --user-read: it marks a model's rewording.".to_owned());
    }
    None
}

/// The refusals of `_memory_edit_inputs` that follow the check of what was asked.
fn refused_texts(options: &Options, cleaned: &Cleaned) -> Option<String> {
    if cleaned.claim.as_deref() == Some("") {
        return Some("the claim is empty.".to_owned());
    }
    if options.short.is_some_and(|short| line_count(short) > 1) {
        return Some("the short form must be one line: it has a line break.".to_owned());
    }
    if cleaned
        .short
        .as_deref()
        .is_some_and(|short| !short.is_empty() && !valid_short(short))
    {
        return Some(format!(
            "the short form must be one line of at most {SHORT_LIMIT} characters."
        ));
    }
    if options
        .topic
        .is_some_and(|topic| !topic.is_empty() && !valid_topic(topic))
    {
        return Some(
            "the topic must be one or two lowercase words, at most 24 characters, not \"other\"."
                .to_owned(),
        );
    }
    None
}

/// Python reads the curation log before its `try`: a log it cannot read ends in a traceback, not in a refusal.
fn log_readable(memory: &Memory) -> Result<(), Outcome> {
    let folder = memory.path.as_deref().and_then(std::path::Path::parent);
    if folder.is_some_and(|folder| {
        let log = folder.join(CURATION_LOG);
        log.exists() && (!log.is_file() || std::fs::File::open(&log).is_err())
    }) {
        return defer_unported("a curation log that is not a readable file");
    }
    Ok(())
}

/// What `_memory_edit_target` refuses before the scan of the texts: a memory that is not active, a `--user-read`
/// without `--short`, a short form stronger than its claim (the words of that refusal are Python's).
fn checks(options: &Options, cleaned: &Cleaned, memory: &Memory) -> Result<(), Outcome> {
    log_readable(memory)?;
    if memory.status != "active" {
        return Err(refuse(&format!(
            "m:{h} is {status}: run mem restore m:{h} to bring it back before editing it.",
            h = memory.handle,
            status = memory.status
        )));
    }
    if options.user_read && cleaned.short.is_none() {
        return Err(refuse(
            "--user-read goes with --short: it says the owner read that text.",
        ));
    }
    let claim = cleaned.claim.as_deref().unwrap_or(&memory.claim);
    if let Some(short) = cleaned.short.as_deref().filter(|short| !short.is_empty())
        && !options.user_read
    {
        match ascii_short_problems(claim, short) {
            None => return defer_unported("a short form with characters outside ASCII"),
            Some(reasons) if !reasons.is_empty() => return Err(refuse(&short_refusal(&reasons))),
            Some(_) => {}
        }
    }
    Ok(())
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

/// `_memory_edit_wording`, `_memory_edit_short` and `_memory_edit_topic_load`: the changes in Python's order, what
/// they touched, and the refusal of a claim that shrinks.
fn plan(
    options: &Options,
    cleaned: &Cleaned,
    memory: &Memory,
    today: &str,
) -> Result<Plan, Outcome> {
    let mut changes: Vec<(String, Option<Value>)> = Vec::new();
    let mut what: Vec<&str> = Vec::new();
    let mut set = |key: &str, value: Option<Value>| changes.push((key.to_owned(), value));
    if let Some(claim) = &cleaned.claim {
        if !options.shrink
            && let Some(message) = shrink_refusal(&memory.claim, claim, false)
        {
            return Err(refuse(&message));
        }
        set("claim", Some(text(claim)));
        what.push("claim");
    }
    if let Some(context) = &cleaned.context {
        set("context", (!context.is_empty()).then(|| text(context)));
        what.push("context");
    }
    if let Some(body) = &cleaned.body {
        if !options.shrink
            && let Some(message) = shrink_refusal(
                memory.body.trim_matches('\n'),
                body.trim_matches('\n'),
                true,
            )
        {
            return Err(refuse(&message));
        }
        set("body", Some(text(body)));
        what.push("body");
    }
    let mut short_removed = false;
    if let Some(short) = &cleaned.short {
        set("short", (!short.is_empty()).then(|| text(short)));
        let by_model = !short.is_empty() && !options.user_read;
        set("short_by", by_model.then(|| Value::Str("model".to_owned())));
        if options.reworded {
            set("reworded", Some(Value::Date(today.to_owned())));
        }
        what.push("short");
    } else if cleaned
        .claim
        .as_deref()
        .is_some_and(|claim| claim != memory.claim)
        && (memory
            .short
            .as_deref()
            .is_some_and(|short| !short.is_empty())
            || memory.short_by.is_some())
    {
        // a short form never outlives the claim it was drawn from
        set("short", None);
        set("short_by", None);
        if memory
            .short
            .as_deref()
            .is_some_and(|short| !short.is_empty())
        {
            what.push("short removed");
            short_removed = true;
        }
    }
    if let Some(topic) = options.topic {
        set("topic", (!topic.is_empty()).then(|| text(topic)));
        what.push("topic");
    }
    if let Some(load) = options.load {
        set(
            "load",
            match load {
                Load::Never => Some(text("no")),
                Load::IndexOnly => Some(text("index")),
                Load::Remove => None,
            },
        );
        what.push("load");
    }
    Ok(Plan {
        effects: vec![Effect::LogBefore("edit"), Effect::Update(changes)],
        stderr: String::new(),
        notice: if short_removed {
            "mem: the short form was removed with the old claim: write a new one with --short\n"
                .to_owned()
        } else {
            String::new()
        },
        lines: vec![format!("m:{}\tedited {}", memory.handle, what.join(", "))],
    })
}

/// `_reword_failed_conflicts`: `--reword-failed` comes with another change.
fn reword_failed_conflicts(options: &Options) -> bool {
    [
        options.claim,
        options.context,
        options.body_file,
        options.short,
        options.topic,
    ]
    .iter()
    .any(Option::is_some)
        || options.load.is_some()
        || options.reworded
        || options.user_read
}

/// `_reword_failed`: note the version the automatic rewording gave up on; nothing else changes.
fn reword_failed(call: &Call, options: &Options) -> Outcome {
    if reword_failed_conflicts(options) {
        return run_locked(call.env, || {
            Ok(done(
                String::new(),
                "mem: --reword-failed stands alone: it changes no other part of the lesson.\n"
                    .to_owned(),
                2,
            ))
        });
    }
    run_without_registry(
        call,
        &COMMAND,
        |_| Ok(()),
        |memory| {
            let versions = version_list(memory);
            let Some((last, _)) = versions.last() else {
                return Err(refuse(&format!(
                    "m:{} has no short form version to give up on.",
                    memory.handle
                )));
            };
            log_readable(memory)?;
            Ok(Plan {
                effects: vec![
                    Effect::LogBefore("edit"),
                    Effect::Update(vec![(
                        "reword_failed".to_owned(),
                        Some(Value::Date(last.clone())),
                    )]),
                ],
                stderr: String::new(),
                notice: String::new(),
                lines: vec![format!("m:{}\tedited reword failed", memory.handle)],
            })
        },
    )
}

/// The body `--body-file` names: `None` when it names none, the refusal Python words when it cannot be a body, and a
/// deferral when only Python can say (a standard input this port cannot read as Python does).
fn read_body(
    call: &Call,
    options: &Options,
    stdin: &dyn Fn() -> Option<String>,
) -> Result<Option<String>, Outcome> {
    let Some(source) = options.body_file.filter(|source| !source.is_empty()) else {
        return Ok(None);
    };
    match body_text(source, stdin) {
        Ok(body) => Ok(Some(body)),
        Err(Unread::Refused(message)) => Err(run_locked(call.env, || Ok(refuse(&message)))),
        Err(Unread::Unjudged) => defer_unported("a standard input Python reads differently"),
    }
}

/// Whether Python refuses the call as a usage error because it asks for nothing (`--reword-failed` asks, and a
/// contradicting flag is refused first). The caller answers it before [`edit`].
#[must_use]
pub fn asks_nothing(options: &Options) -> bool {
    !options.reword_failed
        && refused_early(options).is_none()
        && options.claim.is_none()
        && options.context.is_none()
        && options.body_file.is_none()
        && options.short.is_none()
        && options.topic.is_none()
        && options.load.is_none()
}

/// `mem memory edit`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`]; a refusal
/// that needs no memory is answered under the write lock, as Python's is. `stdin` is standard input as Python
/// reads it, for `--body-file -`; `None` when the caller cannot vouch for the text.
#[must_use]
pub fn edit(call: &Call, options: &Options, stdin: &dyn Fn() -> Option<String>) -> Edited {
    let asks = Cell::new(false);
    let outcome = answered(call, options, stdin, &asks);
    let settle_check = asks.get() && matches!(outcome, Outcome::Done { code: 0, .. });
    Edited {
        outcome,
        settle_check,
    }
}

/// [`edit`]'s answer; `asks` is set by the edit of a record that asks for a settle check once it is written.
fn answered(
    call: &Call,
    options: &Options,
    stdin: &dyn Fn() -> Option<String>,
    asks: &Cell<bool>,
) -> Outcome {
    if options.reword_failed {
        return reword_failed(call, options);
    }
    let answer = |message: &str| run_locked(call.env, || Ok(refuse(message)));
    if let Some(message) = refused_early(options) {
        return answer(&message);
    }
    let body = match read_body(call, options, stdin) {
        Ok(body) => body,
        Err(outcome) => return outcome,
    };
    let cleaned = Cleaned {
        claim: options.claim.map(squash),
        context: options.context.map(squash),
        short: options.short.map(squash),
        body,
    };
    if let Some(message) = refused_texts(options, &cleaned) {
        return answer(&message);
    }
    let texts: Vec<&str> = [
        &cleaned.claim,
        &cleaned.context,
        &cleaned.body,
        &cleaned.short,
    ]
    .into_iter()
    .filter_map(|text| text.as_deref().filter(|text| !text.is_empty()))
    .collect();
    if let Some(name) = secret_in(&texts) {
        return run_locked(call.env, || {
            Ok(done(
                String::new(),
                format!(
                    "mem: the text looks like it contains a secret ({name}); nothing was written.\n"
                ),
                4,
            ))
        });
    }
    run_with(
        call,
        &COMMAND,
        &texts,
        |memory| checks(options, &cleaned, memory),
        |memory| {
            asks.set(asks_settle_check(call.env, memory.scope, memory.origin));
            plan(options, &cleaned, memory, call.today)
        },
    )
}

#[cfg(test)]
mod tests;
