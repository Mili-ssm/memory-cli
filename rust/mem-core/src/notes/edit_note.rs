//! `mem note edit NOTE [--section HEADING --body-file PATH] [--claim TEXT] [--topics A,B] [--shrink]`
//! (`commands/edit.py` `cmd_note`): the text of one section, the claim or the topics of a note replaced, written
//! through the undo log of `note_edit.rs`.
//!
//! The decisions come first and any of them can hand the call to Python: the body file, the scans, the note, its
//! new text, the files the write needs. A refusal Python words before it writes is answered here (exit 2; a secret
//! or a hard term 4, a soft term 5). Python takes no write lock for this command. A body file that cannot be read
//! is Python's, which words the operating system's error.

use super::meta::get;
use super::note_edit::{self, Prepared, Snapshot, refusal, section_span, set_field};
use super::resolve::handle;
use super::synthesis::{headings, plain_shrink};
use super::topics::Topics;
use crate::config::Env;
use crate::files;
use crate::memories::{
    Outcome, defer_byte_exact, defer_unported, done, screen_refusing, writable_store,
};
use crate::py;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub note: &'a str,
    /// `--section` and `--body-file`.
    pub section: Option<(&'a str, &'a str)>,
    pub claim: Option<&'a str>,
    /// `--topics`, as given.
    pub topics: Option<&'a str>,
    pub shrink: bool,
    pub approved: bool,
    pub today: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
    /// Standard input as `sys.stdin.read()` gives it (BOM removed, CR LF read as LF), for a body file `-`; `None`
    /// when it cannot be read as Python does (a terminal, bytes Python decodes another way).
    pub stdin: &'a dyn Fn() -> Option<String>,
}

/// `common._read_body` of a file, or of standard input for `-`: the text with every line end read as `\n`, ending in
/// one; the refusal when it is no body, `Defer` when the file cannot be read.
fn read_body(source: &str, stdin: &dyn Fn() -> Option<String>) -> Result<String, Outcome> {
    let text = if source == "-" {
        // the stdin closure hands over Python's text: byte order mark removed, CR LF turned into LF, a lone CR kept
        let Some(text) = stdin() else {
            return defer_unported(
                "a standard input Python reads differently or this port cannot read",
            );
        };
        text
    } else {
        let Ok(bytes) = std::fs::read(source) else {
            return defer_unported("a body file Python words the read error of");
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return Err(refusal("cannot read the body: file is not valid UTF-8"));
        };
        let text = py::universal_newlines(&text);
        text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
    };
    let mut body = text;
    if py::strip(&body).is_empty() {
        return Err(refusal("the body is empty"));
    }
    if py::strip(body.split('\n').next().unwrap_or("")) == "---" {
        return Err(refusal(
            "the body starts with a frontmatter fence: pass the text after the frontmatter",
        ));
    }
    if !body.ends_with('\n') {
        body.push('\n');
    }
    Ok(body)
}

/// `_check_body`: the text holds no `## ` heading outside code.
fn require_no_heading(text: &str) -> Result<(), Outcome> {
    let framed = format!("---\nx: 1\n---\n{text}");
    let lines: Vec<&str> = framed.split('\n').collect();
    match headings(&lines, 3).first() {
        Some((_, title)) => Err(refusal(&format!(
            "the text contains a `## {title}` heading: a section is one heading and its text"
        ))),
        None => Ok(()),
    }
}

/// `_note_replace_section`: the note's text with the text of the `## section` replaced.
fn replace_section(text: &str, section: &str, body: &str, shrink: bool) -> Result<String, Outcome> {
    let (mut lines, head, end) = section_span(text, section)?;
    let new = body.trim_matches('\n');
    if new.is_empty() {
        return Err(refusal("the section text is empty"));
    }
    require_no_heading(new)?;
    if !shrink {
        let old = lines[head + 1..end].join("\n");
        plain_shrink(old.trim_matches('\n'), new, true).map_err(|why| refusal(&why))?;
    }
    let mut tail: Vec<&str> = vec![""];
    tail.extend(new.split('\n'));
    tail.push("");
    lines.splice(head + 1..end, tail);
    Ok(lines.join("\n"))
}

/// `_note_replace_claim`: the note's text with its claim replaced.
fn replace_claim(text: &str, meta: &Value, claim: &str, shrink: bool) -> Result<String, Outcome> {
    let Some(Value::Str(old)) = get(meta, "claim") else {
        return Err(refusal("the note has no claim: only a knowledge note does"));
    };
    if claim.is_empty() {
        return Err(refusal("the claim is empty"));
    }
    if !shrink {
        plain_shrink(old, claim, false).map_err(|why| refusal(&why))?;
    }
    set_field(text, "claim", Some(&Value::Str(claim.to_owned())))
}

/// `_note_require_topic`: the topic exists, belongs to the domain of the note's folder and comes with its
/// ancestors.
fn require_topic(
    topic: &str,
    topics: &[String],
    known: &Topics,
    path: &Path,
) -> Result<(), Outcome> {
    if !known.contains(topic) {
        return Err(refusal(&format!(
            "unknown topic '{topic}': use an id from topics.yaml"
        )));
    }
    let name = |folder: Option<&Path>| {
        folder
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
    };
    let folder = path.parent();
    let (domain, shelf) = (name(folder), name(folder.and_then(Path::parent)));
    let root = known.root_of(topic);
    if matches!(shelf.as_deref(), Some("literature" | "knowledge"))
        && domain.as_deref() != Some(root)
    {
        let Some(domain) = domain else {
            return defer_unported("a note without a folder");
        };
        return Err(refusal(&format!(
            "topic '{topic}' belongs to the domain {root}, not to {domain}, where the note lives"
        )));
    }
    if let Some(missing) = known
        .ancestors(topic)
        .into_iter()
        .find(|a| !topics.iter().any(|t| t == a))
    {
        return Err(refusal(&format!(
            "topic '{topic}' needs its ancestor '{missing}' in the list too"
        )));
    }
    Ok(())
}

/// `_note_replace_topics`: the note's text with its topics replaced.
fn replace_topics(
    text: &str,
    path: &Path,
    topics: &[String],
    known: &Topics,
) -> Result<String, Outcome> {
    if topics.is_empty() {
        return Err(refusal("at least one topic is required"));
    }
    for topic in topics {
        require_topic(topic, topics, known, path)?;
    }
    let listed = Value::List(topics.iter().map(|t| Value::Str(t.clone())).collect());
    set_field(text, "topics", Some(&listed))
}

/// What the call changes, normalized as `_note_edit_options` does.
struct Changes<'a> {
    section: Option<(&'a str, String)>,
    claim: Option<String>,
    topics: Option<Vec<String>>,
}

/// `_edited_note_text`: the note's new text and what changed.
fn edited_text(
    call: &Request,
    snap: &Snapshot,
    known: &Topics,
    changes: &Changes,
) -> Result<(String, Vec<String>), Outcome> {
    let mut text = snap.text.clone();
    let mut what = Vec::new();
    if let Some((section, body)) = &changes.section {
        text = replace_section(&text, section, body, call.shrink)?;
        what.push(format!(
            "section {}",
            py::squash(section.strip_prefix("## ").unwrap_or(section))
        ));
    }
    if let Some(claim) = &changes.claim {
        text = replace_claim(&text, &snap.meta, claim, call.shrink)?;
        what.push("claim".to_owned());
    }
    if let Some(topics) = &changes.topics {
        text = replace_topics(&text, &snap.path, topics, known)?;
        what.push("topics".to_owned());
    }
    if get(&snap.meta, "updated").is_some() {
        text = set_field(&text, "updated", Some(&Value::Str(call.today.to_owned())))?;
    }
    Ok((text, what))
}

/// Everything the write needs, decided.
struct Plan {
    root: PathBuf,
    snap: Snapshot,
    new: String,
    what: Vec<String>,
    prepared: Prepared,
}

/// The decisions: the plan the write follows, or the answer (a refusal, or a hand-over to Python).
fn decide(call: &Request, store: &Path, changes: &Changes) -> Result<Plan, Outcome> {
    let Ok(root) = files::real_path(store) else {
        return defer_unported("a store Python resolves differently");
    };
    if files::stat_raises(&root) {
        return defer_byte_exact("a stat Python raises on");
    }
    let (path, rel) = note_edit::locate(&root, call.note)?;
    let snap = note_edit::snapshot(&root, &path, &rel)?;
    let Ok(known) = Topics::load(&root) else {
        return defer_unported("a topics.yaml Python reads or words differently");
    };
    let (new, what) = edited_text(call, &snap, &known, changes)?;
    let prepared = note_edit::prepare(&root, &snap, call.new_group)?;
    Ok(Plan {
        root,
        snap,
        new,
        what,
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
            ("action", Json::Str("edit".to_owned())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    done(
        format!(
            "{}\tedited {}\n",
            handle(&plan.snap.rel),
            plan.what.join(", ")
        ),
        String::new(),
        0,
    )
}

/// `_note_edit_options`: the topics of `--topics`, stripped, without the empty ones and the repeated ones.
fn listed(option: &str) -> Vec<String> {
    let mut topics: Vec<String> = Vec::new();
    for topic in option.split(',').map(py::strip).filter(|t| !t.is_empty()) {
        if !topics.iter().any(|seen| seen == topic) {
            topics.push(topic.to_owned());
        }
    }
    topics
}

/// Runs `mem note edit`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn edit_note(call: &Request) -> Outcome {
    let store = match writable_store(call.store) {
        Ok(store) => store,
        Err(outcome) => return outcome,
    };
    let body = match call.section {
        Some((_, file)) => match read_body(file, call.stdin) {
            Ok(body) => Some(body),
            Err(outcome) => return outcome,
        },
        None => None,
    };
    let changes = Changes {
        section: call.section.zip(body.clone()).map(|((s, _), b)| (s, b)),
        claim: call.claim.map(py::squash),
        topics: call.topics.map(listed),
    };
    let mut texts: Vec<&str> = vec![
        call.section.map_or("", |(section, _)| section),
        body.as_deref().unwrap_or(""),
        changes.claim.as_deref().unwrap_or(""),
    ];
    texts.extend(changes.topics.iter().flatten().map(String::as_str));
    let screened = match screen_refusing(call.env, (&texts, &texts), "note", true, call.approved) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let decision = decide(call, store, &changes);
    // Python makes the forbidden-terms list in its scan, before it looks at the note.
    if !matches!(decision, Err(Outcome::Defer(_)))
        && let Err(outcome) = screened.make_list()
    {
        return outcome;
    }
    match decision {
        Ok(plan) => write_and_report(call, &plan),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::{listed, replace_section};

    const NOTE: &str =
        "---\nclaim: x\n---\n\n## Claim\n\nx.\n\n## Applies when\n\nAlways.\n\n## Next\n\ny\n";

    #[test]
    fn a_section_text_is_replaced_between_blank_lines() {
        let text = replace_section(NOTE, " applies   when", "x", true);
        assert!(text.is_err(), "the heading is matched in full");
        let text =
            replace_section(NOTE, "## Applies  when", "\nNew\ntext\n\n", true).expect("edited");
        assert!(
            text.contains("## Applies when\n\nNew\ntext\n\n## Next"),
            "{text}"
        );
    }

    #[test]
    fn a_heading_in_the_text_is_refused() {
        assert!(replace_section(NOTE, "Applies when", "a\n## Other\n", true).is_err());
        assert!(replace_section(NOTE, "Applies when", "```\n## Other\n```\n", true).is_ok());
    }

    #[test]
    fn the_topics_are_stripped_without_empty_or_repeated_ones() {
        assert_eq!(listed(" a , b,,a ,"), ["a", "b"]);
        assert_eq!(listed(" , ").len(), 0);
    }
}
