//! The text of a file once a note is renamed: the links to the note (`commands/edit.py` `_link_edits`,
//! `_link_points_at`), and the `superseded_by` and `distinct_from` fields that name its handle
//! (`_rename_handle_fields`).

use super::super::discover::split;
use super::super::meta::get;
use super::super::search::links::{is_external, mask_code, target_spans};
use super::Unjudged;
use crate::files;
use crate::frontmatter::set_field;
use crate::platform::files::relpath;
use crate::py::quote::unquote;
use crate::yaml::Value;
use std::path::Path;

/// A target Python reads differently on Windows (a drive, a backslash).
fn windows_odd(raw: &str, windows: bool) -> bool {
    windows && raw.contains([':', '\\'])
}

/// `_link_points_at`: whether the link `target` (`raw` is its path part) in the file `base` points at the file `old`.
fn points_at(base: &Path, target: &str, raw: &str, old: &Path) -> bool {
    if is_external(target) || raw.is_empty() {
        return false;
    }
    let decoded = unquote(raw);
    if decoded.contains('\0') {
        return false; // Python's `ValueError`, which `_link_points_at` answers with False
    }
    files::resolve(&base.parent().unwrap_or(base).join(decoded)) == old
}

/// The byte offset of the `chars`-th character of `text`, or its end.
fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(at, _)| at)
}

/// What a link to the old file becomes.
#[derive(Clone, Copy)]
enum Becomes<'a> {
    /// The file name of the path part changes (`rename`): prefix, `#anchor` and link text are kept.
    Name(&'a str),
    /// The whole path part is recomputed from the folder of the file that holds the link (`unify`, `new_path`).
    Path(&'a Path),
}

/// `_link_edits` for a rename: `text` of the file `base` with each relative link to `old` pointing at `new_name`,
/// and their count. Links are found in the text with its code masked in place, so every offset stays valid; only
/// the file name of the path part changes: prefix, `#anchor` and link text are kept.
///
/// # Errors
/// [`Unjudged`] for a link Python resolves in a way this port does not.
pub(super) fn link_edits(
    text: &str,
    base: &Path,
    old: &Path,
    new_name: &str,
    windows: bool,
) -> Result<(String, usize), Unjudged> {
    edit_links(text, base, old, Becomes::Name(new_name), windows)
}

/// `_link_edits` with `new_path` (resolved, like `old` and `base`): the whole path part of each link to `old`
/// is recomputed from the folder of `base`, because the note may sit in another folder.
///
/// # Errors
/// [`Unjudged`] as [`link_edits`], and for a path that cannot be made relative.
pub(in crate::notes) fn link_edits_to(
    text: &str,
    base: &Path,
    old: &Path,
    new_path: &Path,
    windows: bool,
) -> Result<(String, usize), Unjudged> {
    edit_links(text, base, old, Becomes::Path(new_path), windows)
}

/// `Path(files.relpath(new_path, base.parent)).as_posix()`.
fn posix_relpath(new_path: &Path, base: &Path) -> Result<String, Unjudged> {
    let unwritten = || Unjudged("a link in it cannot be rewritten as a relative path");
    let from = base.parent().unwrap_or(base);
    let rel = relpath(new_path, from).map_err(|_| unwritten())?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    parts.map(|parts| parts.join("/")).ok_or_else(unwritten)
}

fn edit_links(
    text: &str,
    base: &Path,
    old: &Path,
    becomes: Becomes,
    windows: bool,
) -> Result<(String, usize), Unjudged> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let mut count = 0;
    for (at, masked) in mask_code(text).split('\n').enumerate() {
        for (start, end) in target_spans(masked, true).into_iter().rev() {
            let target = &masked[start..end];
            let raw = target.split('#').next().unwrap_or("");
            // such a path may resolve only on the system that wrote it: judged by the file it names
            let named = raw.rsplit(['/', '\\', ':']).next();
            if !is_external(target)
                && windows_odd(raw, windows)
                && named == old.file_name().and_then(|name| name.to_str())
            {
                return Err(Unjudged(
                    "a link in it is a Windows path to the note, write it with / first",
                ));
            }
            if !points_at(base, target, raw, old) {
                continue;
            }
            let line = &lines[at];
            let first = masked[..start].chars().count();
            let whole = raw.chars().count();
            let tail = byte_of(line, first + whole);
            lines[at] = match becomes {
                Becomes::Name(new_name) => {
                    let name = raw.rsplit('/').next().unwrap_or(raw).chars().count();
                    let cut = byte_of(line, first + whole - name);
                    format!("{}{new_name}{}", &line[..cut], &line[tail..])
                }
                Becomes::Path(new_path) => format!(
                    "{}{}{}",
                    &line[..byte_of(line, first)],
                    posix_relpath(new_path, base)?,
                    &line[tail..]
                ),
            };
            count += 1;
        }
    }
    Ok((lines.join("\n"), count))
}

/// `_rename_handle_fields`: `text` with the `superseded_by` and `distinct_from` values that name the note `old`
/// naming `new`, and their count.
///
/// # Errors
/// [`Unjudged`] for a value that cannot be rewritten.
pub(super) fn handle_fields(text: &str, old: &str, new: &str) -> Result<(String, usize), Unjudged> {
    let Ok((meta, _, _)) = split(text) else {
        return Ok((text.to_owned(), 0));
    };
    let unwritten =
        |_| Unjudged("superseded_by or distinct_from cannot be rewritten, fix it first");
    let (mut text, mut count) = (text.to_owned(), 0);
    if matches!(get(&meta, "superseded_by"), Some(Value::Str(name)) if name == old) {
        text = set_field(&text, "superseded_by", Some(&Value::Str(new.to_owned())))
            .map_err(unwritten)?;
        count += 1;
    }
    if let Some(Value::List(names)) = get(&meta, "distinct_from")
        && names.contains(&Value::Str(old.to_owned()))
    {
        let mut handles = Vec::new();
        for name in names {
            let Value::Str(name) = name else {
                return Err(Unjudged(
                    "distinct_from is not a list of names, fix it first",
                ));
            };
            handles.push(if name == old { new } else { name }.to_owned());
        }
        handles.sort();
        let handles = Value::List(handles.into_iter().map(Value::Str).collect());
        text = set_field(&text, "distinct_from", Some(&handles)).map_err(unwritten)?;
        count += 1;
    }
    Ok((text, count))
}

#[cfg(test)]
mod tests;
