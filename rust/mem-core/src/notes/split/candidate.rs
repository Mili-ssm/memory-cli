//! `candidate_input`: the proposal a split starts from, with the snapshot of the files it would change.

use super::find::{self, Candidate, Part};
use super::{no_links, refusal, reply, warned};
use crate::files;
use crate::memories::Outcome;
use crate::notes::discover::note_files;
use crate::notes::meta::get;
use crate::notes::synthesis::{
    Entry, Loaded, Section, Unlinked, entries, is_handle, is_summary, load, load_one, section_ref,
    topics_of_broken,
};
use crate::notes::{Note, Topics, TopicsError, discover_notes};
use crate::yaml::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

const UNLOADED: &str = "a file in syntheses/ does not load; run mem check";
const LINKED: &str =
    "a file the split reads is a link or under one: replace it with a regular file";

/// What the words of the call resolved to.
pub(super) struct Resolved<'a> {
    pub(super) syn: &'a Loaded,
    pub(super) section: &'a Section,
    pub(super) candidate: &'a Candidate,
    pub(super) conflicts: Vec<&'a str>,
    /// The destination synthesis, when its topic is declared by one.
    pub(super) destination: Option<&'a Loaded>,
    /// The destination file below the store, `/`-separated.
    pub(super) path: String,
}

pub(super) fn json(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

pub(super) fn json_list<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let items: Vec<String> = items.into_iter().map(json).collect();
    format!("[{}]", items.join(", "))
}

/// `common._section_ref` and the uniqueness check that opens `_resolve`, before anything else is read: the part
/// `s:<handle>#<section>` must name a synthesis that loads and one section that is no summary and has no twin.
fn named_part(root: &Path, reference: &str) -> Result<(), Outcome> {
    match section_ref(root, reference) {
        Ok(_) => {}
        Err(Unlinked::Refused(message)) => return refusal(&message),
        Err(Unlinked::Defer(why)) => return refusal(why),
    }
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    let (handle, section) = name.split_once('#').unwrap_or((name, ""));
    let Ok(Some((syn, _))) = load_one(root, handle) else {
        return refusal(UNLOADED);
    };
    let twins = syn.sections.iter().filter(|s| s.handle == section).count();
    if is_summary(section) || twins != 1 {
        return refusal("part must name a unique non-summary section");
    }
    Ok(())
}

/// The synthesis and the section the reference names; `named_part` has refused every other shape.
fn section_of<'a>(
    library: &'a [Loaded],
    reference: &str,
) -> Result<(&'a Loaded, &'a Section), Outcome> {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    let (handle, section) = name.split_once('#').unwrap_or((name, ""));
    let found = library.iter().find(|s| s.handle == handle).and_then(|syn| {
        syn.sections
            .iter()
            .find(|s| s.handle == section)
            .map(|s| (syn, s))
    });
    found.map_or_else(
        || refusal("part must name a unique non-summary section"),
        Ok,
    )
}

/// `path.exists()` for the destination of a new synthesis: a dangling link and a path that cannot be read are
/// refused too.
fn occupied(path: &Path) -> Result<bool, Outcome> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => refusal(&files::io_error(path, &error).message),
    }
}

/// `_resolve`: the refusals of Python's after the part, in its order; a link on a path it reads is refused.
pub(super) fn resolve<'a>(
    root: &Path,
    library: &'a [Loaded],
    found: &'a [Candidate],
    reference: &str,
    topic: &str,
) -> Result<Resolved<'a>, Outcome> {
    let (syn, section_part) = section_of(library, reference)?;
    let section = reference.rsplit_once('#').map_or("", |(_, s)| s);
    let name = format!("{}#{section}", syn.handle);
    let Some(candidate) = found.iter().find(|c| c.part == name && c.topic == topic) else {
        return refusal("no such split candidate");
    };
    let mut conflicts: Vec<&str> = found
        .iter()
        .filter(|c| {
            c.part == name
                && c.topic != topic
                && c.notes.iter().any(|n| candidate.notes.contains(n))
        })
        .map(|c| c.topic.as_str())
        .collect();
    conflicts.sort_unstable();
    let mut declaring = library
        .iter()
        .filter(|s| s.topics.iter().any(|t| t == topic));
    let destination = declaring.next();
    if declaring.next().is_some() {
        return refusal("multiple syntheses declare the destination topic");
    }
    let path = match destination {
        Some(dest) => Some(dest.rel.clone()),
        None => is_handle(topic).then(|| format!("syntheses/{topic}.md")),
    };
    let invalid = |path: &str| {
        if path == syn.rel {
            return Ok(true);
        }
        Ok(destination.is_none() && occupied(&root.join(path))?)
    };
    let Some(path) = path else {
        return refusal("invalid or occupied destination");
    };
    if invalid(&path)? {
        return refusal("invalid or occupied destination");
    }
    let linked = |rel: &str| !no_links(root, &rel.split('/').collect::<Vec<_>>());
    if [syn.rel.as_str(), path.as_str(), "topics.yaml"]
        .into_iter()
        .any(linked)
    {
        return refusal(LINKED);
    }
    Ok(Resolved {
        syn,
        section: section_part,
        candidate,
        conflicts,
        destination,
        path,
    })
}

/// `_part_of_notes`: the notes whose `part_of` is the reference.
fn members<'a>(notes: &'a [Note], name: &'a str) -> impl Iterator<Item = &'a str> {
    notes
        .iter()
        .filter(|n| n.error.is_none())
        .filter(move |n| matches!(get(&n.meta, "part_of"), Some(Value::Str(part)) if part == name))
        .map(|n| n.rel.as_str())
}

/// `_snapshot`: the digest of each file the split reads (`None` for one that is not there), in `Path` order.
pub(super) fn snapshot_entries(
    root: &Path,
    resolved: &Resolved,
    notes: &[Note],
) -> Result<Vec<(String, Option<String>)>, Outcome> {
    let name = &resolved.candidate.part;
    let mut rels: BTreeSet<Vec<&str>> = BTreeSet::new();
    for rel in [
        resolved.syn.rel.as_str(),
        resolved.path.as_str(),
        "topics.yaml",
    ]
    .into_iter()
    .chain(members(notes, name))
    {
        rels.insert(rel.split('/').collect());
    }
    let mut entries = Vec::new();
    for parts in rels {
        if !no_links(root, &parts) {
            return refusal(LINKED);
        }
        let rel = parts.join("/");
        let digest = match std::fs::read(root.join(&rel)) {
            Ok(bytes) => Some(format!("{:x}", Sha256::digest(bytes))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return refusal(&format!("cannot read {rel}: {error}")),
        };
        entries.push((rel, digest));
    }
    Ok(entries)
}

/// The snapshot as the JSON object `--candidate` prints.
fn snapshot(root: &Path, resolved: &Resolved, notes: &[Note]) -> Result<String, Outcome> {
    let entries: Vec<String> = snapshot_entries(root, resolved, notes)?
        .into_iter()
        .map(|(rel, digest)| {
            let digest = digest.map_or("null".to_owned(), |d| json(&d));
            format!("{}: {digest}", json(&rel))
        })
        .collect();
    Ok(format!("{{{}}}", entries.join(", ")))
}

/// The answer of `--candidate PART TOPIC` for the store at `store`.
#[must_use]
pub fn candidate(store: &Path, part: &str, topic: &str) -> Outcome {
    match answer(&files::resolve(store), part, topic) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

/// Python reads a note for `_part_of_notes` with CRLF as the only newline it converts, `discover_notes` with
/// universal newlines: a lone CR makes the two disagree on what a note holds, so such a store is refused.
fn lone_cr_free(root: &Path) -> Result<(), Outcome> {
    let lone = |path: &Path| {
        std::fs::read(path).is_ok_and(|bytes| {
            bytes
                .iter()
                .enumerate()
                .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
        })
    };
    if let Some((_, _, rel)) = note_files(root).iter().find(|(_, path, _)| lone(path)) {
        return refusal(&format!(
            "{rel} has a carriage return that ends no line: convert it to LF first"
        ));
    }
    Ok(())
}

/// What the store holds that a split reads: the syntheses, the notes and the candidates found among them.
pub(super) struct Context {
    pub(super) library: Vec<Loaded>,
    pub(super) notes: Vec<Note>,
    pub(super) found: Vec<Candidate>,
    /// The lines for standard error that name the broken syntheses the split does without.
    pub(super) left_out: String,
}

/// The broken syntheses a split to `topic` can do without, one line each. One that declares the topic, or whose
/// topics cannot be read, may be the destination: the split is refused then.
fn left_out(root: &Path, topic: &str) -> Result<String, Outcome> {
    let mut lines = String::new();
    for entry in entries(root).or_else(|_| refusal(UNLOADED))? {
        let Entry::Broken { rel, .. } = entry else {
            continue;
        };
        let topics = topics_of_broken(&root.join(&rel));
        if topics.is_none_or(|listed| listed.iter().any(|t| t == topic)) {
            return refusal(&format!(
                "{rel} does not load and may be the synthesis of the topic {topic}: repair it first (see mem check)"
            ));
        }
        lines = lines
            + "mem: "
            + &rel
            + " does not load and was left out of the split: repair it (see mem check)\n";
    }
    Ok(lines)
}

/// The reads `_resolve` starts from.
pub(super) fn context(root: &Path, reference: &str, topic: &str) -> Result<Context, Outcome> {
    named_part(root, reference)?;
    let known = Topics::load(root).or_else(|error| {
        refusal(&match error {
            TopicsError::Message(message) => message,
            TopicsError::Unsupported => {
                "topics.yaml is not valid YAML or holds a topic id that is not text".to_owned()
            }
        })
    })?;
    let library = load(root).or_else(|_| refusal(UNLOADED))?;
    let left_out = left_out(root, topic)?;
    lone_cr_free(root)?;
    let notes = discover_notes(root);
    let parts: Vec<Part> = library
        .iter()
        .flat_map(|syn| {
            syn.sections
                .iter()
                .filter(|s| !is_summary(&s.handle))
                .map(|s| Part {
                    name: format!("{}#{}", syn.handle, s.handle),
                    topics: &syn.topics,
                })
        })
        .collect();
    let found = find::find(&notes, &parts, &known);
    Ok(Context {
        library,
        notes,
        found,
        left_out,
    })
}

fn answer(root: &Path, part: &str, topic: &str) -> Result<Outcome, Outcome> {
    let Context {
        library,
        notes,
        found,
        left_out,
    } = context(root, part, topic)?;
    let resolved = resolve(root, &library, &found, part, topic)?;
    let expected = snapshot(root, &resolved, &notes)?;
    let destination = resolved
        .destination
        .map_or(topic, |dest| dest.handle.as_str());
    let text = json(&resolved.section.text);
    Ok(warned(
        reply(&format!(
            "{{\"proposal\": {{\"part\": {}, \"topic\": {}, \"parent_text\": {text}, \"child_heading\": {}, \
         \"child_text\": \"\", \"expected\": {expected}}}, \"original\": {text}, \"destination\": {}, \
         \"moves\": {}, \"conflicts\": {}}}",
            json(part),
            json(topic),
            json(topic),
            json(destination),
            json_list(resolved.candidate.notes.iter().map(String::as_str)),
            json_list(resolved.conflicts.iter().copied()),
        )),
        &left_out,
    ))
}
