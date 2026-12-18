//! `mem synthesis refs s:HANDLE --file PATH` (`commands/synthesis.py` `_refs*`; `syntheses/edit.py`
//! `change_references`): the note references of a synthesis added or removed from a file of proposals, one
//! `SECTION | UNIT | add TARGET` or `SECTION | UNIT | remove TARGET` per line, by unit number and target, never by
//! text.
//!
//! The decisions come first, in Python's order: the synthesis, the proposals, then part by part what each proposal
//! comes to (`change.rs`), whether the part still passes its checks (a proposal that would break it is refused
//! alone, the others are applied one at a time), and the member notes that stay current and get the new
//! `part_of_hash`. Nothing changed prints the lines and writes nothing; otherwise the synthesis and the notes are
//! one logged group (`structure.rs`: `ready`, `finish`). A part, a link or a note this port does not read as Python
//! does, and a proposals file Python decodes differently, go to Python before any write.

use super::change::{Proposal, change_references};
use super::join::apply_part_text;
use super::logged::Change;
use super::part::{split_ref, target_of};
use super::plan::is_handle;
use super::section::{self, SUMMARY, bumped};
use super::sources;
use super::structure::{
    CURATION_LOG, FOLDER, Planned, Stop, finish, group_entries, lf, members_of_each, ready,
    refused, synthesis_text,
};
use super::units::{is_current, note_fingerprint, without_all_references};
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, done, writable_store};
use crate::platform::safe_io;
use crate::py;
use crate::py::repr::repr_str;
use crate::usage;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// What the call asks.
pub struct RefsRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    /// `s:HANDLE`, as given.
    pub target: &'a str,
    /// `--file`.
    pub file: &'a str,
    pub today: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

/// One proposal: its line, the unit, whether it adds, and the target.
struct Item {
    line: String,
    unit: usize,
    add: bool,
    target: String,
}

/// What the proposals for one part came to.
struct PartOutcome {
    refused: Vec<String>,
    count_line: Option<String>,
    added: usize,
    removed: usize,
    /// The part's text before and after, when it changed.
    change: Option<(String, String)>,
}

fn stop(code: i32, message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), code)
}

fn unported(why: &'static str) -> Stop {
    Stop::Outcome(Outcome::unported(why))
}

/// `_refs_read_file`: the proposal file as `Path.read_text` gives it, or the answer.
fn read_proposals(file: &str) -> Result<String, Outcome> {
    // Python names the path as `pathlib` spells it, which this port does not rewrite
    let plain = !file.is_empty()
        && !file.starts_with("./")
        && !file.ends_with('/')
        && !file.contains("//")
        && !file.contains("/./");
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if plain => {
            let why = files::io_error(Path::new(file), &error).message;
            return Err(stop(1, &format!("cannot read the file: {why}")));
        }
        Err(_) => {
            return Err(Outcome::unported(
                "a proposals file Python names differently",
            ));
        }
    };
    String::from_utf8(bytes)
        .map(|text| py::universal_newlines(&text))
        .map_err(|_| Outcome::unported("a proposals file that is not UTF-8"))
}

/// `_refs_parse_line`: the section, unit, action and target of a proposal line; `Ok(None)` when it is not one.
fn parse_line(line: &str) -> Result<Option<(String, Item)>, Stop> {
    let cells: Vec<&str> = line.splitn(3, '|').map(py::strip).collect();
    let [section, unit, action] = cells.as_slice() else {
        return Ok(None);
    };
    let (word, rest) = match action.find(py::is_space) {
        Some(at) => (&action[..at], action[at..].trim_start_matches(py::is_space)),
        None => (*action, ""),
    };
    if rest.is_empty() || !matches!(word, "add" | "remove") {
        return Ok(None);
    }
    if !unit.chars().all(|c| c.is_ascii_digit()) {
        // `str.isdigit` is true for digits of other scripts, which `int` then reads or refuses
        return if unit.is_ascii() || unit.is_empty() {
            Ok(None)
        } else {
            Err(unported("a unit number Python reads differently"))
        };
    }
    if unit.is_empty() {
        return Ok(None);
    }
    let digits = unit.trim_start_matches('0');
    if digits.len() > 18 {
        return Err(unported("a unit number out of range"));
    }
    let number = digits.parse().unwrap_or(0);
    Ok(Some((
        (*section).to_owned(),
        Item {
            line: py::strip(line).to_owned(),
            unit: number,
            add: word == "add",
            target: py::strip(rest).to_owned(),
        },
    )))
}

type Proposals = Vec<(String, Vec<Item>)>;

/// `_refs_proposals`: the proposals by section handle, in order, and a refused line for each malformed one.
fn proposals(raw: &str) -> Result<(Proposals, Vec<String>), Stop> {
    let mut refusals = Vec::new();
    let mut by_part: Proposals = Vec::new();
    for line in py::splitlines(raw) {
        if py::strip(line).is_empty() || line.trim_start_matches(py::is_space).starts_with('#') {
            continue;
        }
        let Some((name, item)) = parse_line(line)? else {
            refusals.push(format!(
                "refused: {}: not `<section> | <unit> | add|remove <target>`",
                py::strip(line)
            ));
            continue;
        };
        match by_part.iter_mut().find(|(seen, _)| *seen == name) {
            Some((_, items)) => items.push(item),
            None => by_part.push((name, vec![item])),
        }
    }
    Ok((by_part, refusals))
}

/// What `attempt` gives: the text, the reason per proposal, and a problem with the whole.
type Attempt = (String, Vec<Option<String>>, Option<String>);

/// The folder and the store the checks of a part read.
struct Where<'a> {
    root: &'a Path,
}

impl Where<'_> {
    fn folder(&self) -> PathBuf {
        self.root.join(FOLDER)
    }

    /// `_refs_attempt`: the part's text with the picked proposals applied, the reason each was refused, and a
    /// problem with the result as a whole.
    fn attempt(&self, part: &str, items: &[Item], picked: &[usize]) -> Result<Attempt, Stop> {
        let wanted: Vec<Proposal> = picked
            .iter()
            .map(|&i| Proposal {
                unit: items[i].unit,
                add: items[i].add,
                target: &items[i].target,
            })
            .collect();
        let (text, why_not) = change_references(&self.folder(), part, &wanted)
            .ok_or_else(|| unported("a part or a link this port does not judge"))?;
        if text == part {
            return Ok((text, why_not, None));
        }
        let (bare_new, bare_old) = (without_all_references(&text), without_all_references(part));
        if bare_new.is_none() || bare_old.is_none() {
            return Err(unported("a part this port does not judge"));
        }
        if bare_new != bare_old {
            let why =
                "the command would change a word of the part (a bug: nothing of it was written)";
            return Ok((text, why_not, Some(why.to_owned())));
        }
        let found = sources::problems(&text, &|target| target_of(self.root, target))
            .map_err(|_| unported("a part this port does not judge"))?;
        let problem = (!found.is_empty())
            .then(|| format!("the part would fail its checks: {}", found.join("; ")));
        Ok((text, why_not, problem))
    }

    /// `_refs_resolve`: the part's new text and the reason each proposal was refused.
    fn resolve(&self, part: &str, items: &[Item]) -> Result<(String, Vec<Option<String>>), Stop> {
        let everyone: Vec<usize> = (0..items.len()).collect();
        let (mut new, mut reasons, problem) = self.attempt(part, items, &everyone)?;
        if problem.is_some() {
            // One line that breaks the part is refused alone; the others are applied one by one.
            let mut kept: Vec<usize> = Vec::new();
            for &i in &everyone {
                if reasons[i].is_some() {
                    continue;
                }
                let trial = [kept.as_slice(), &[i]].concat();
                match self.attempt(part, items, &trial)?.2 {
                    Some(why) => reasons[i] = Some(why),
                    None => kept.push(i),
                }
            }
            new = self.attempt(part, items, &kept)?.0;
        }
        Ok((new, reasons))
    }
}

fn quoted(name: &str) -> String {
    let mut out = String::new();
    repr_str(&mut out, name);
    out
}

/// `_refs_part_outcome`.
fn part_outcome(
    (doc, handle): (&section::Doc, &str),
    at: &Where,
    (name, items): &(String, Vec<Item>),
) -> Result<PartOutcome, Stop> {
    let named: Vec<&section::Section> = doc.sections.iter().filter(|s| s.handle == *name).collect();
    let why = if name == SUMMARY {
        Some("the Summary takes no references".to_owned())
    } else if named.is_empty() {
        Some(format!("no section {}", quoted(name)))
    } else if named.len() > 1 {
        Some(format!(
            "the handle {} is repeated: rename one heading first",
            quoted(name)
        ))
    } else {
        None
    };
    if let Some(why) = why {
        return Ok(PartOutcome {
            refused: items
                .iter()
                .map(|item| format!("refused: {}: {why}", item.line))
                .collect(),
            count_line: None,
            added: 0,
            removed: 0,
            change: None,
        });
    }
    let part = &named[0].text;
    let (new, reasons) = at.resolve(part, items)?;
    let failed: Vec<String> = items
        .iter()
        .zip(&reasons)
        .filter_map(|(item, reason)| {
            reason
                .as_ref()
                .map(|why| format!("refused: {}: {why}", item.line))
        })
        .collect();
    let count = |add: bool| {
        items
            .iter()
            .zip(&reasons)
            .filter(|(item, reason)| reason.is_none() && item.add == add)
            .count()
    };
    let (added, removed) = (count(true), count(false));
    Ok(PartOutcome {
        count_line: Some(format!(
            "s:{handle}#{name}: added {added}, removed {removed}, refused {}",
            failed.len()
        )),
        refused: failed,
        added,
        removed,
        change: (new != *part).then(|| (part.clone(), new)),
    })
}

/// `_refs_note_edits` for every changed part (`(handle#name, part before and after)`), reading the store once: the
/// member notes that were current get the new `part_of_hash`.
fn note_edits(
    root: &Path,
    changed: &[(String, (String, String))],
) -> Result<Vec<(PathBuf, String, String, String)>, Stop> {
    let references: Vec<&str> = changed
        .iter()
        .map(|(reference, _)| reference.as_str())
        .collect();
    let members = members_of_each(root, &references).map_err(Stop::Outcome)?;
    let mut edits = Vec::new();
    for ((_, (old, new)), members) in changed.iter().zip(members) {
        for member in members {
            let target = format!("../{}", member.rel);
            let unread = || unported("a part this port does not judge");
            let new_stamp = note_fingerprint(new, &target).ok_or_else(unread)?;
            let current = is_current(member.stamp.as_ref(), old, &target).ok_or_else(unread)?;
            let same = matches!(&member.stamp, Some(Value::Str(stored)) if *stored == new_stamp);
            if current && !same {
                lf(&member.text, &member.rel)?;
                let text = crate::frontmatter::set_field(
                    &member.text,
                    "part_of_hash",
                    Some(&Value::Str(new_stamp)),
                )
                .map_err(|_| unported("a note Python words differently"))?;
                edits.push((member.path, member.rel, member.text, text));
            }
        }
    }
    Ok(edits)
}

/// Runs `mem synthesis refs`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn change_refs(call: &RefsRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    run(call, root).unwrap_or_else(|stopped| match stopped {
        Stop::Refused(message) => refused(&message),
        Stop::Outcome(outcome) => outcome,
    })
}

fn run(call: &RefsRequest, root: &Path) -> Result<Outcome, Stop> {
    let (handle, section) = split_ref(call.target);
    let path = root.join(FOLDER).join(format!("{handle}.md"));
    if !is_handle(handle) || !files::is_file(&path) {
        return Ok(stop(1, &format!("no synthesis named {}", call.target)));
    }
    if section.is_some() {
        return Err(Stop::Refused("refs takes s:<handle>".to_owned()));
    }
    let raw = match read_proposals(call.file) {
        Ok(raw) => raw,
        Err(outcome) => return Ok(outcome),
    };
    let text = synthesis_text(&path, handle)?;
    lf(&text, &format!("{handle}.md"))?;
    let doc = section::parse(&text).map_err(|_| unported("a file Python reads differently"))?;
    let (by_part, malformed) = proposals(&raw)?;
    if by_part.is_empty() && malformed.is_empty() {
        return Ok(stop(1, "the file holds no proposal"));
    }
    let at = Where { root };
    let mut new_file = text.clone();
    let mut changed: Vec<(String, (String, String))> = Vec::new();
    let (mut counts, mut refusals) = (Vec::new(), Vec::new());
    let (mut added, mut removed) = (0, 0);
    for entry in &by_part {
        let outcome = part_outcome((&doc, handle), &at, entry)?;
        if let Some(change) = &outcome.change {
            new_file = apply_part_text(&new_file, &entry.0, &change.1)
                .ok_or_else(|| unported("a file Python reads differently"))?;
            changed.push((format!("{handle}#{}", entry.0), change.clone()));
        }
        counts.extend(outcome.count_line);
        refusals.extend(outcome.refused);
        added += outcome.added;
        removed += outcome.removed;
    }
    let notes = note_edits(root, &changed)?;
    let refused_lines: Vec<String> = malformed.into_iter().chain(refusals).collect();
    let summary = format!(
        "s:{handle}: added {added}, removed {removed}, refused {}",
        refused_lines.len()
    );
    let lines: Vec<String> = counts
        .into_iter()
        .chain(refused_lines)
        .chain([summary])
        .collect();
    if added + removed == 0 {
        return Ok(done(format!("{}\n", lines.join("\n")), String::new(), 0));
    }
    let planned = plan(
        path,
        (handle, &text, &bumped(&new_file, call.today)),
        notes,
        lines,
    );
    ready(&planned, root)?;
    let group = (call.new_group)().ok_or_else(|| unported("no random id for the log group"))?;
    let entries = group_entries(&planned, "refs", &group, &usage::utc_now());
    let log = root.join(CURATION_LOG);
    Ok(finish(
        (call.env, root, call.cwd),
        "refs",
        &planned,
        &|| safe_io::append_text(&log, &entries),
    ))
}

/// The files of the group: the synthesis, then each note, and the lines to print.
fn plan(
    path: PathBuf,
    (handle, old, new): (&str, &str, &str),
    notes: Vec<(PathBuf, String, String, String)>,
    lines: Vec<String>,
) -> Planned {
    let mut changes = vec![Change {
        path,
        old: old.as_bytes().to_vec(),
        new: new.as_bytes().to_vec(),
    }];
    let mut rels = vec![format!("{FOLDER}/{handle}.md")];
    for (path, rel, before, after) in notes {
        changes.push(Change {
            path,
            old: before.into_bytes(),
            new: after.into_bytes(),
        });
        rels.push(rel);
    }
    Planned {
        changes,
        rels,
        lines,
    }
}

#[cfg(test)]
mod tests;
