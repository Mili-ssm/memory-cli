//! `change_references` of `syntheses/edit.py` (`_RefEditor`), for `mem synthesis refs` and the one proposal
//! `mem synthesis integrate` makes, an `add`: the reference to a note listed on the part's `Sources:` line goes at the end of one unit, after the
//! references already there. The part is one this port reads as Python does (characters it knows, no escape Python
//! decodes into a replacement character or a `#`): any other part gives `None`.

use super::chars::all_known;
use super::references;
use super::section::sources_line;
use super::sources::{is_relative, links};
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

/// `_resolved(base, target)` for the links of the part and of its `Sources:` line: the target unquoted as
/// `urllib.parse.unquote` does. `None` for an escape that Python decodes into a replacement character or a `#`, a
/// NUL or a `\` (a separator on Windows only).
fn resolved_unquoted(base: &Path, target: &str) -> Option<PathBuf> {
    let file = references::file_part(target)?;
    if file.contains(['\0', '\\']) {
        return None;
    }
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
                file: resolved_unquoted(base, target)?,
            })
        })
        .collect()
}

/// One proposal of a file for `mem synthesis refs`: a unit number, add or remove, and the note's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::notes) struct Proposal<'a> {
    pub unit: usize,
    pub add: bool,
    pub target: &'a str,
}

/// An edit of the text: (position, input order, end, replacement), sorted as Python sorts its tuples.
type Edit = (usize, i64, usize, String);

/// The characters that separate a trailing reference from its sentence (`units._GAP`).
const GAP: &[u8] = b" \t,;";

/// A link this port cannot resolve as Python does.
struct Unresolved;

/// `_RefEditor`: the state of one `change_references` call.
struct Editor<'a> {
    text: &'a str,
    base: &'a Path,
    found: references::Found,
    sources: Vec<Listed<'a>>,
    edits: Vec<Edit>,
    /// Unit number to the starts of the trailing references to take out.
    removed: Vec<(usize, Vec<usize>)>,
    seen: Vec<(usize, bool, PathBuf)>,
}

impl<'a> Editor<'a> {
    fn new(base: &'a Path, text: &'a str) -> Option<Self> {
        if !all_known(text) {
            return None;
        }
        let found = references::parse(text);
        if found.undecodable {
            return None;
        }
        Some(Editor {
            text,
            base,
            found,
            sources: listed(text, base)?,
            edits: Vec::new(),
            removed: Vec::new(),
            seen: Vec::new(),
        })
    }

    /// `judge`: apply one proposal; `Some(reason)` when refused. `None` for a link this port cannot resolve.
    fn judge(&mut self, order: usize, p: Proposal) -> Result<Option<String>, Unresolved> {
        let n = p.unit;
        let want = resolved_unquoted(self.base, p.target).ok_or(Unresolved)?;
        if !(1..=self.found.units.len()).contains(&n) {
            return Ok(Some(format!("the part has no unit {n}")));
        }
        if !self.sources.iter().any(|link| link.file == want) {
            return Ok(Some(format!(
                "{} is not on the part's Sources line",
                p.target
            )));
        }
        let key = (n, p.add, want.clone());
        if self.seen.contains(&key) {
            return Ok(Some(format!(
                "the unit is already changed by an earlier line for {}",
                p.target
            )));
        }
        let own = self.own(n, &want).ok_or(Unresolved)?;
        let reason = if p.add {
            self.add(order, (n, p.target), &want, &own)?
        } else {
            self.remove(n, p.target, &own)
        };
        if reason.is_none() {
            self.seen.push(key);
        }
        Ok(reason)
    }

    /// The references of unit `n` (indexes of `found.refs`, by position) that name `want`.
    fn own(&self, n: usize, want: &Path) -> Option<Vec<usize>> {
        let (start, end) = self.found.units[n - 1];
        let mut own = Vec::new();
        for (i, r) in self.found.refs.iter().enumerate() {
            let inside =
                (start..end).contains(&r.start) && !self.found.orphan_starts.contains(&r.start);
            if inside
                && resolved_unquoted(self.base, &self.text[r.label_end + 2..r.end - 1])? == want
            {
                own.push(i);
            }
        }
        own.sort_by_key(|&i| self.found.refs[i].start);
        Some(own)
    }

    fn add(
        &mut self,
        order: usize,
        (n, target): (usize, &str),
        want: &Path,
        own: &[usize],
    ) -> Result<Option<String>, Unresolved> {
        let (start, end) = self.found.units[n - 1];
        if !own.is_empty() {
            return Ok(Some(format!("unit {n} already carries {target}")));
        }
        if self.text[start..end]
            .trim_start_matches(py::is_space)
            .starts_with('|')
        {
            return Ok(Some(format!("unit {n} is a table row")));
        }
        let link = self
            .sources
            .iter()
            .find(|link| link.file == want)
            .ok_or(Unresolved)?;
        self.edits.push((
            end,
            i64::try_from(order).unwrap_or(i64::MAX),
            end,
            format!(" [{}]({})", link.label, link.target),
        ));
        Ok(None)
    }

    fn remove(&mut self, n: usize, target: &str, own: &[usize]) -> Option<String> {
        if own.is_empty() {
            return Some(format!("unit {n} does not carry {target}"));
        }
        let Some(&first) = own.iter().find(|&&i| self.found.refs[i].trailing) else {
            return Some(format!(
                "the reference to {target} in unit {n} is inside the sentence: it is part of its words"
            ));
        };
        let at = self.found.refs[first].start;
        match self.removed.iter_mut().find(|(unit, _)| *unit == n) {
            Some((_, gone)) => gone.push(at),
            None => self.removed.push((n, vec![at])),
        }
        None
    }

    /// `_removal`: the unit's run of trailing references written again without the removed ones, a space before each.
    fn removal(&self, n: usize, gone: &[usize]) -> Edit {
        let (lo, hi) = self.found.units[n - 1];
        let mut run: Vec<&references::RefSpan> = self
            .found
            .refs
            .iter()
            .filter(|r| {
                r.trailing
                    && !self.found.orphan_starts.contains(&r.start)
                    && (lo..hi).contains(&r.start)
            })
            .collect();
        run.sort_by_key(|r| r.start);
        let mut start = run[0].start;
        while start > lo && GAP.contains(&self.text.as_bytes()[start - 1]) {
            start -= 1;
        }
        let kept =
            run.iter()
                .filter(|r| !gone.contains(&r.start))
                .fold(String::new(), |mut out, r| {
                    out.push(' ');
                    out.push_str(&self.text[r.start..r.end]);
                    out
                });
        (start, -1, run[run.len() - 1].end, kept)
    }

    fn result(&self) -> String {
        let mut edits = self.edits.clone();
        edits.extend(self.removed.iter().map(|(n, gone)| self.removal(*n, gone)));
        edits.sort();
        let mut out = self.text.to_owned();
        for (start, _, end, replacement) in edits.iter().rev() {
            out.replace_range(*start..*end, replacement);
        }
        out
    }
}

/// What `change_references` gives: the text and, per proposal, the reason it was refused (`None` when applied).
pub(in crate::notes) type Changed = (String, Vec<Option<String>>);

/// `change_references(text, base, proposals)`: the part's text with references added or removed, and per proposal
/// the reason Python refuses it. `base` is the folder the part's links are relative to. `None` for a part or a
/// link this port does not judge.
pub(in crate::notes) fn change_references(
    base: &Path,
    text: &str,
    proposals: &[Proposal],
) -> Option<Changed> {
    let mut editor = Editor::new(base, text)?;
    let mut reasons = Vec::with_capacity(proposals.len());
    for (order, proposal) in proposals.iter().enumerate() {
        reasons.push(editor.judge(order, *proposal).ok()?);
    }
    Some((editor.result(), reasons))
}

/// `change_references(text, base, [(n, "add", target)])` and its one reason: the text with the reference of the
/// note `target` names added to unit `n`, or why Python refuses. `None` for a part or a link this port does not
/// judge.
pub(in crate::notes) fn add_reference(
    base: &Path,
    text: &str,
    n: usize,
    target: &str,
) -> Option<Added> {
    let proposal = Proposal {
        unit: n,
        add: true,
        target,
    };
    let (new, mut reasons) = change_references(base, text, &[proposal])?;
    Some(match reasons.remove(0) {
        Some(why) => Added::Refused(why),
        None => Added::Text(new),
    })
}

#[cfg(test)]
mod tests;
