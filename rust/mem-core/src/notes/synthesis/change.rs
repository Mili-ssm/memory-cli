//! `change_references` of `syntheses/edit.py` (`_RefEditor`) for the one proposal `mem synthesis integrate` makes,
//! an `add`: the reference to a note listed on the part's `Sources:` line goes at the end of one unit, after the
//! references already there. The part is one this port judges as Python does (`verdict::judged`): any other part
//! gives `None`. Removing a reference is not ported: nothing native reaches it.

use super::references;
use super::section::sources_line;
use super::sources::{is_relative, links};
use super::verdict::judged;
use crate::files;
use crate::py;
use std::path::{Path, PathBuf};

/// What an `add` made of the part.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::notes) enum Added {
    /// The part's text with the reference written.
    Text(String),
    /// Python's reason for refusing the proposal.
    Refused(String),
}

/// `_resolved(base, target)`: the file a link names. `None` for a target this port cannot resolve as Python does
/// (a `%` escape Python unquotes, a `\` that is a separator on Windows only).
pub(super) fn resolved(base: &Path, target: &str) -> Option<PathBuf> {
    if target.contains(['%', '\\']) {
        return None;
    }
    let file = target.split('#').next().unwrap_or("");
    Some(files::resolve(&base.join(file)))
}

/// A link of the `Sources:` line: its label and its target.
struct Listed<'a> {
    label: &'a str,
    target: &'a str,
    file: PathBuf,
}

/// The relative links of the part's `Sources:` line, resolved (`_link_on_sources`, `_RefEditor.sources`).
fn listed<'a>(text: &'a str, base: &Path) -> Option<Vec<Listed<'a>>> {
    let line = sources_line(text).unwrap_or("");
    links(line)
        .into_iter()
        .filter(|(_, target)| is_relative(target))
        .map(|(range, target)| {
            // `[label](target)`: the label ends before `](`, which the target and its `)` follow.
            let label_end = range.end - target.len() - 3;
            Some(Listed {
                label: &line[range.start + 1..label_end],
                target,
                file: resolved(base, target)?,
            })
        })
        .collect()
}

/// `change_references(text, base, [(n, "add", target)])` and its one reason: the text with the reference of the
/// note `target` names added to unit `n`, or why Python refuses. `base` is the folder the part's links are relative
/// to. `None` for a part or a link this port does not judge.
pub(in crate::notes) fn add_reference(
    base: &Path,
    text: &str,
    n: usize,
    target: &str,
) -> Option<Added> {
    if !judged(text) {
        return None;
    }
    let found = references::parse(text);
    if found.unjudged {
        return None;
    }
    let refused = |why: String| Some(Added::Refused(why));
    if !(1..=found.units.len()).contains(&n) {
        return refused(format!("the part has no unit {n}"));
    }
    let want = resolved(base, target)?;
    let sources = listed(text, base)?;
    let Some(link) = sources.iter().find(|link| link.file == want) else {
        return refused(format!("{target} is not on the part's Sources line"));
    };
    let (start, end) = found.units[n - 1];
    for r in &found.refs {
        let own = (start..end).contains(&r.start) && !found.orphan_starts.contains(&r.start);
        if own && resolved(base, &text[r.label_end + 2..r.end - 1])? == want {
            return refused(format!("unit {n} already carries {target}"));
        }
    }
    if text[start..end]
        .trim_start_matches(py::is_space)
        .starts_with('|')
    {
        return refused(format!("unit {n} is a table row"));
    }
    let added = format!(" [{}]({})", link.label, link.target);
    Some(Added::Text(format!(
        "{}{added}{}",
        &text[..end],
        &text[end..]
    )))
}

#[cfg(test)]
mod tests;
