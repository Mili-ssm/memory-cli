//! `candidate_input`: the proposal a split starts from, with the snapshot of the files it would change.

use super::find::{self, Candidate, Part};
use super::{no_links, reply};
use crate::files;
use crate::memories::{Outcome, defer};
use crate::notes::discover::note_files;
use crate::notes::meta::get;
use crate::notes::synthesis::{Loaded, is_handle, is_summary, load};
use crate::notes::{Note, Topics, discover_notes};
use crate::yaml::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;

/// What the words of the call resolved to.
struct Resolved<'a> {
    syn: &'a Loaded,
    text: &'a str,
    candidate: &'a Candidate,
    conflicts: Vec<&'a str>,
    /// The destination synthesis, when its topic is declared by one.
    destination: Option<&'a Loaded>,
    /// The destination file below the store, `/`-separated.
    path: String,
}

fn json(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

fn json_list<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let items: Vec<String> = items.into_iter().map(json).collect();
    format!("[{}]", items.join(", "))
}

/// `document.split_ref` and the section it names: `Err` for what Python refuses in its words.
fn section_of<'a>(
    library: &'a [Loaded],
    reference: &str,
) -> Result<(&'a Loaded, &'a str), Outcome> {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    let Some((handle, section)) = name.split_once('#').filter(|(_, s)| !s.is_empty()) else {
        return defer("a reference without a section");
    };
    let Some(syn) = library.iter().find(|s| s.handle == handle) else {
        return defer("no such synthesis");
    };
    if !is_handle(handle) || is_summary(section) {
        return defer("a reference Python refuses");
    }
    let mut named = syn.sections.iter().filter(|s| s.handle == section);
    match (named.next(), named.next()) {
        (Some(found), None) => Ok((syn, &found.text)),
        _ => defer("a part that is missing or not unique"),
    }
}

/// `_resolve`: every refusal of Python's is a deferral.
fn resolve<'a>(
    root: &Path,
    library: &'a [Loaded],
    found: &'a [Candidate],
    reference: &str,
    topic: &str,
) -> Result<Resolved<'a>, Outcome> {
    let (syn, text) = section_of(library, reference)?;
    let section = reference.rsplit_once('#').map_or("", |(_, s)| s);
    let name = format!("{}#{section}", syn.handle);
    let Some(candidate) = found.iter().find(|c| c.part == name && c.topic == topic) else {
        return defer("no such split candidate");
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
        return defer("several syntheses declare the destination topic");
    }
    let path = match destination {
        Some(dest) => dest.rel.clone(),
        None if is_handle(topic) => format!("syntheses/{topic}.md"),
        None => return defer("a destination that is no handle"),
    };
    let occupied = destination.is_none() && std::fs::symlink_metadata(root.join(&path)).is_ok();
    if path == syn.rel || occupied {
        return defer("an invalid or occupied destination");
    }
    let linked = |rel: &str| !no_links(root, &rel.split('/').collect::<Vec<_>>());
    if [syn.rel.as_str(), path.as_str(), "topics.yaml"]
        .into_iter()
        .any(linked)
    {
        return defer("a link on a path the split reads");
    }
    Ok(Resolved {
        syn,
        text,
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

/// `_snapshot`: the digest of each file the split reads (`null` for one that is not there), in `Path` order.
fn snapshot(
    root: &Path,
    resolved: &Resolved,
    notes: &[Note],
    name: &str,
) -> Result<String, Outcome> {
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
            return defer("a link on a path the split reads");
        }
        let rel = parts.join("/");
        let digest = match std::fs::read(root.join(&rel)) {
            Ok(bytes) => json(&format!("{:x}", Sha256::digest(bytes))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => "null".to_owned(),
            Err(_) => return defer("a file Python cannot read"),
        };
        entries.push(format!("{}: {digest}", json(&rel)));
    }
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
/// universal newlines: a lone CR makes the two disagree on what a note holds, so such a store is Python's.
fn lone_cr_free(root: &Path) -> Result<(), Outcome> {
    let lone = |path: &Path| {
        std::fs::read(path).is_ok_and(|bytes| {
            bytes
                .iter()
                .enumerate()
                .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
        })
    };
    if note_files(root).iter().any(|(_, path, _)| lone(path)) {
        return defer("a note with a lone carriage return");
    }
    Ok(())
}

fn answer(root: &Path, part: &str, topic: &str) -> Result<Outcome, Outcome> {
    let library = load(root).or_else(|_| defer("a synthesis Python reads differently"))?;
    let known = Topics::load(root).or_else(|_| defer("topics Python words itself"))?;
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
    let resolved = resolve(root, &library, &found, part, topic)?;
    let name = &resolved.candidate.part;
    let expected = snapshot(root, &resolved, &notes, name)?;
    let destination = resolved
        .destination
        .map_or(topic, |dest| dest.handle.as_str());
    let text = json(resolved.text);
    Ok(reply(&format!(
        "{{\"proposal\": {{\"part\": {}, \"topic\": {}, \"parent_text\": {text}, \"child_heading\": {}, \
         \"child_text\": \"\", \"expected\": {expected}}}, \"original\": {text}, \"destination\": {}, \
         \"moves\": {}, \"conflicts\": {}}}",
        json(part),
        json(topic),
        json(topic),
        json(destination),
        json_list(resolved.candidate.notes.iter().map(String::as_str)),
        json_list(resolved.conflicts.iter().copied()),
    )))
}
