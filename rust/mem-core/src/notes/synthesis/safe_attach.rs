//! `_safe_attach` of `commands/curate.py` before the attach runs (`_curate_attach_refusal`): why `mem curate apply
//! --safe` leaves a note unattached, or `None` when the part's `Sources:` line links it and it is not part of a
//! synthesis yet. Every answer is Python's own words; what this port does not read as Python does (a note with a
//! carriage return, a byte order mark or a frontmatter it does not accept, a link it cannot resolve, a log Python
//! cannot append to) is a deferral. Nothing is written.

use super::link::{Unlinked, section_ref};
use super::part::log_is_usable;
use super::references::file_part;
use super::section::sources_line;
use super::sources::{is_relative, links};
use super::{FOLDER, note_fingerprint};
use crate::config::is_store;
use crate::files;
use crate::memories::Outcome;
use crate::notes::discover::split;
use crate::notes::meta;
use crate::notes::resolve::{Resolved, resolve_note};
use crate::platform::store_write::CURATION_LOG;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

const BOM: &str = "\u{feff}";

fn unjudged() -> Outcome {
    Outcome::unported("a note or part Python reads or words differently")
}

/// The files the `Sources:` line of a part links, resolved from the synthesis folder (`sec.sources`).
fn cited(root: &Path, text: &str) -> Option<Vec<PathBuf>> {
    let base = files::resolve(&root.join(FOLDER));
    links(sources_line(text).unwrap_or(""))
        .into_iter()
        .filter(|(_, target)| is_relative(target))
        .map(|(_, target)| {
            let file = file_part(target).filter(|file| !file.contains(['\0', '\\']))?;
            Some(files::resolve(&base.join(file)))
        })
        .collect()
}

/// `_safe_attach` up to its `edit._attach`: the reason the note is left, `None` when it will be attached.
///
/// # Errors
/// A deferral, before anything is written.
pub fn judge_attach(
    store: Option<&Path>,
    note: &str,
    target: &str,
) -> Result<Option<String>, Outcome> {
    let Some(root) = store.filter(|root| is_store(root)) else {
        return Ok(Some("no writable store".to_owned()));
    };
    let (path, rel) = match resolve_note(root, note, true) {
        Resolved::Many(_) => return Ok(Some("the note name is ambiguous".to_owned())),
        Resolved::None => return Ok(Some("no such note".to_owned())),
        Resolved::One(path, rel) => (path, rel),
    };
    let linked = match section_ref(root, target) {
        Ok(linked) => linked,
        Err(Unlinked::Refused(message)) => return Ok(Some(message)),
        Err(Unlinked::Defer(why)) => return Err(Outcome::unported(why)),
    };
    let text = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|text| !text.contains('\r') && !text.starts_with(BOM))
        .ok_or_else(unjudged)?;
    let (data, _, _) = split(&text).map_err(|_| unjudged())?;
    match meta::get(&data, "part_of") {
        None | Some(Value::Null) => {}
        Some(Value::Str(part)) if part.is_empty() => {}
        Some(Value::Str(part)) => return Ok(Some(format!("the note is already part of s:{part}"))),
        Some(_) => return Err(unjudged()),
    }
    // both sides resolved, as Python compares `Path.resolve()`s: a store under a link (macOS `/var`) or a Windows
    // short name must not make a cited note look uncited
    if !cited(root, &linked.text)
        .ok_or_else(unjudged)?
        .contains(&files::resolve(&path))
    {
        return Ok(Some(
            "the part's Sources line does not link the note".to_owned(),
        ));
    }
    if note_fingerprint(&linked.text, &format!("../{rel}")).is_none()
        || !log_is_usable(&root.join(CURATION_LOG))
    {
        return Err(unjudged());
    }
    Ok(None)
}
