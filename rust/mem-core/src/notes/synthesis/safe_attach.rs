//! `_safe_attach` of `commands/curate.py` before the attach runs (`_curate_attach_refusal`): why `mem curate apply
//! --safe` leaves a note unattached, or `None` when the part's `Sources:` line links it and it is not part of a
//! synthesis yet. A note, part or log that cannot be read is a reason too. Nothing is written.

use super::link::{Unlinked, section_ref};
use super::reference::{log_is_usable, unusable_log};
use super::references::file_part;
use super::section::sources_line;
use super::sources::{is_relative, links};
use super::{FOLDER, note_fingerprint};
use crate::config::is_store;
use crate::files;
use crate::memories::Outcome;
use crate::notes::discover::{normalized, split};
use crate::notes::meta;
use crate::notes::resolve::{Resolved, resolve_note};
use crate::platform::store_write::CURATION_LOG;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

const UNREAD: &str = "the note or the part cannot be read";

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
/// None at present.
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
        Err(Unlinked::Defer(why)) => return Ok(Some(why.to_owned())),
    };
    let unread = || Ok(Some(UNREAD.to_owned()));
    let Some(text) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return unread();
    };
    let Ok((data, _, _)) = split(&normalized(&text)) else {
        return unread();
    };
    match meta::get(&data, "part_of") {
        None | Some(Value::Null) => {}
        Some(Value::Str(part)) if part.is_empty() => {}
        Some(Value::Str(part)) => return Ok(Some(format!("the note is already part of s:{part}"))),
        Some(_) => return unread(),
    }
    // both sides resolved, as Python compares `Path.resolve()`s: a store under a link (macOS `/var`) or a Windows
    // short name must not make a cited note look uncited
    let Some(cited) = cited(root, &linked.text) else {
        return unread();
    };
    if !cited.contains(&files::resolve(&path)) {
        return Ok(Some(
            "the part's Sources line does not link the note".to_owned(),
        ));
    }
    let log = root.join(CURATION_LOG);
    if note_fingerprint(&linked.text, &format!("../{rel}")).is_none() {
        return unread();
    }
    Ok((!log_is_usable(&log)).then(|| unusable_log(&log)))
}
