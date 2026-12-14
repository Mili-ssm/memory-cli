//! `split_plan.prepare_split`: the files a split writes, with their old and new bytes, made without touching the
//! store.
//!
//! Every step follows Python's order. A refusal Python words and this port words is `Err(Done)` (exit 2); every
//! other refusal, and every part, file or store this port does not judge as Python does, is [`Outcome::Defer`].

use super::candidate::{Resolved, context, resolve, snapshot_entries};
use super::proposal::Proposal;
use super::{no_links, refusal};
use crate::config::{self, Env};
use crate::memories::scan::{read_terms, secret_in, term_hits};
use crate::memories::{Outcome, defer_byte_exact, defer_unported};
use crate::notes::integrate::{member_edits, plain_notes};
use crate::notes::synthesis::set_part_of;
use crate::notes::synthesis::{
    apply_part_text, bumped, conserves, handle_of, is_accepted, is_summary, note_fingerprint,
    render, supports, vouched, with_section, with_see_also,
};
use crate::py;
use std::collections::BTreeMap;
use std::path::Path;

const FORBIDDEN_TERMS: &str = "forbidden-terms";

/// One file the split writes: its path from the store (`/`), its bytes before (`None` = not there) and after.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub rel: String,
    pub old: Option<Vec<u8>>,
    pub new: Vec<u8>,
}

/// `split_plan.SplitPlan`.
#[derive(Debug)]
pub(super) struct Plan {
    pub original: String,
    pub parent_text: String,
    pub child_text: String,
    pub destination: String,
    pub moves: Vec<String>,
    pub conflicts: Vec<String>,
    pub changes: Vec<Change>,
}

/// A dict assignment: the change replaces the one of the same file, keeping its place, else goes last.
fn upsert(changes: &mut Vec<Change>, change: Change) {
    match changes.iter_mut().find(|c| c.rel == change.rel) {
        Some(seen) => *seen = change,
        None => changes.push(change),
    }
}

/// The text of a file Python reads with `edit._lf`: UTF-8 and LF only; `defer` otherwise.
fn lf_text(root: &Path, rel: &str) -> Result<(Vec<u8>, String), Outcome> {
    let Ok(bytes) = std::fs::read(root.join(rel)) else {
        return defer_unported("a file Python cannot read");
    };
    match String::from_utf8(bytes.clone()) {
        Ok(text) if !text.contains('\r') => Ok((bytes, text)),
        _ => defer_unported("a file with carriage returns or not UTF-8"),
    }
}

/// The checks on the texts of the proposal: Python's order, from the bodies to the secret and term scans.
fn check_texts(
    root: &Path,
    env: &Env,
    original: &str,
    (heading, parent, child): (&str, &str, &str),
) -> Result<(), Outcome> {
    if py::strip(parent).is_empty() || py::strip(child).is_empty() {
        return refusal("both part bodies are required");
    }
    if [parent, child]
        .iter()
        .any(|text| text.split('\n').any(|line| line.starts_with("##")))
    {
        return defer_unported("a text with a heading");
    }
    if !is_accepted(root, original) {
        return defer_unported("an original part Python refuses");
    }
    let texts = [heading, parent, child];
    let refused = || refusal("secret or forbidden term in proposal");
    if secret_in(&texts).is_some() {
        return refused();
    }
    // no folder to look in (`forbidden_file` is `None`): Python reads no terms
    let terms = match config::config_dir(env).map(|base| base.join(FORBIDDEN_TERMS)) {
        Some(list) => match read_terms(&list) {
            Ok(terms) => terms,
            Err(_) => return defer_unported("a forbidden-terms list Python reads differently"),
        },
        None => Vec::new(),
    };
    match term_hits(&texts, &terms, Some("synthesis")) {
        Ok(hits) if hits.is_empty() => Ok(()),
        Ok(_) => refused(),
        Err(_) => defer_unported("terms Python scans differently"),
    }
}

/// The proposal's texts after the `See also` links.
struct Texts<'a> {
    heading: &'a str,
    parent: &'a str,
    child: &'a str,
}

/// The two files of the split: the synthesis with the part's new text, and the destination with the new section.
fn file_changes(
    root: &Path,
    resolved: &Resolved,
    (texts, topic): (&Texts, &str),
    today: &str,
) -> Result<Vec<Change>, Outcome> {
    let (syn, section) = (resolved.syn, resolved.section);
    let (old, text) = lf_text(root, &syn.rel)?;
    let Some(applied) = apply_part_text(&text, &section.handle, texts.parent) else {
        return defer_unported("a file Python edits differently");
    };
    let mut changes = vec![Change {
        rel: syn.rel.clone(),
        old: Some(old),
        new: bumped(&applied, today).into_bytes(),
    }];
    let (heading, child) = (texts.heading, texts.child);
    let (old, new) = if resolved.destination.is_some() {
        let (old, text) = lf_text(root, &resolved.path)?;
        let Some(new) = with_section(root, &text, (heading, child), today) else {
            return defer_unported("a section Python refuses to add");
        };
        (Some(old), new)
    } else {
        if heading.chars().any(char::is_control) {
            return defer_unported("a control character in the heading");
        }
        let Ok(head) = render((heading, &[topic]), heading, today) else {
            return defer_unported("a value the emitter refuses");
        };
        let head = head.trim_end_matches(py::is_space);
        (None, format!("{head}\n\n## {heading}\n\n{child}\n"))
    };
    changes.push(Change {
        rel: resolved.path.clone(),
        old,
        new: new.into_bytes(),
    });
    Ok(changes)
}

/// The member notes of the part (new `part_of_hash`) and the moved notes (`part_of` the destination).
fn note_changes(
    root: &Path,
    resolved: &Resolved,
    texts: &Texts,
    destination: &str,
    changes: &mut Vec<Change>,
) -> Result<(), Outcome> {
    if plain_notes(root).is_err() {
        return defer_unported("a note Python reads differently");
    }
    let old = &resolved.section.text;
    let edits = member_edits(root, &resolved.candidate.part, (old, texts.parent))
        .or_else(|_| defer_unported("a member note Python reads differently"))?;
    for edit in edits {
        let (rel, old, new) = (edit.rel, Some(edit.old), edit.new);
        upsert(changes, Change { rel, old, new });
    }
    for rel in &resolved.candidate.notes {
        if !no_links(root, &rel.split('/').collect::<Vec<_>>()) {
            return defer_unported("a link on a note path");
        }
        let (old, text) = lf_text(root, rel)?;
        let stamp = note_fingerprint(texts.child, &format!("../{rel}"));
        let Some(new) = stamp.and_then(|stamp| set_part_of(&text, destination, &stamp)) else {
            return defer_unported("a note Python refuses to join");
        };
        let change = Change {
            rel: rel.clone(),
            old: Some(old),
            new: new.into_bytes(),
        };
        upsert(changes, change);
    }
    Ok(())
}

/// `prepare_split` for the proposal; `today` is the day the files are stamped.
pub(super) fn prepare(
    root: &Path,
    proposal: &Proposal,
    today: &str,
    env: &Env,
) -> Result<Plan, Outcome> {
    let ctx = context(root, &proposal.part)?;
    let resolved = resolve(
        root,
        &ctx.library,
        &ctx.found,
        &proposal.part,
        &proposal.topic,
    )?;
    let snapshot: BTreeMap<String, Option<String>> = snapshot_entries(root, &resolved, &ctx.notes)?
        .into_iter()
        .collect();
    if proposal.expected != snapshot {
        return refusal("split snapshot changed");
    }
    let (syn, section) = (resolved.syn, resolved.section);
    let heading = py::squash(&proposal.child_heading);
    if !vouched(&heading) {
        return defer_unported("a heading with a character Python's Unicode may read differently");
    }
    let handle = handle_of(&heading);
    if handle.is_empty()
        || is_summary(&handle)
        || resolved
            .destination
            .is_some_and(|dest| dest.sections.iter().any(|s| s.handle == handle))
    {
        return refusal("invalid or colliding child section");
    }
    let (parent, child) = (
        proposal.parent_text.trim_matches('\n'),
        proposal.child_text.trim_matches('\n'),
    );
    check_texts(root, env, &section.text, (&heading, parent, child))?;
    let moves = &resolved.candidate.notes;
    if conserves(root, &section.text, (parent, child)) != Some(true) {
        return defer_unported(
            "a conservation problem Python words with paths and figures, or parts not judged",
        );
    }
    match supports(root, child, moves) {
        Some(true) => {}
        Some(false) => return refusal("child sources must support every moved note"),
        None => return defer_unported("a source link this port does not resolve"),
    }
    let name_of = |rel: &str| rel.rsplit('/').next().unwrap_or("").to_owned();
    let (dest_name, syn_name) = (name_of(&resolved.path), name_of(&syn.rel));
    let stem = dest_name.strip_suffix(".md").unwrap_or(&dest_name);
    let destination = format!("{stem}#{handle}");
    if !destination
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'#'))
    {
        return defer_byte_exact("a destination name Python quotes differently");
    }
    let parent = with_see_also(parent, &heading, &format!("{dest_name}#{handle}"));
    let child = with_see_also(
        child,
        &section.heading,
        &format!("{syn_name}#{}", section.handle),
    );
    if !is_accepted(root, &parent) || !is_accepted(root, &child) {
        return defer_unported("a part Python refuses");
    }
    let texts = Texts {
        heading: &heading,
        parent: &parent,
        child: &child,
    };
    let mut changes = file_changes(root, &resolved, (&texts, &proposal.topic), today)?;
    note_changes(root, &resolved, &texts, &destination, &mut changes)?;
    Ok(Plan {
        original: section.text.clone(),
        parent_text: parent.clone(),
        child_text: child.clone(),
        destination,
        moves: moves.clone(),
        conflicts: resolved.conflicts.iter().map(|c| (*c).to_owned()).collect(),
        changes,
    })
}
