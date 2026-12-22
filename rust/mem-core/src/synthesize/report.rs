//! The checker's report (`pipeline.py` `parse_report` and the functions under it) as a function of the text the
//! checker wrote; the caller reads the file.

use super::pipe::fields;
use super::sections::{Number, is_digit, section_handle};
use crate::py;

/// One unsupported claim (`CLAIM_LINE`), the part as a handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub part: String,
    pub start: String,
    pub kind: String,
    pub note: String,
    pub fix: String,
}

/// What a `REF:` line says about the reference a sentence has or lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Missing,
    Wrong,
}

/// One `REF:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRow {
    pub part: String,
    pub number: Number,
    pub kind: RefKind,
    /// The wrong target; none for a missing one.
    pub current: Option<String>,
    /// The target to add.
    pub target: Option<String>,
}

/// The state of a note after the judge (`NOTE: <path> used|unused`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteState {
    Used,
    Unused,
}

/// The checker's report (`parse_report`'s dict).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub checked: Number,
    pub unsupported: Number,
    /// Note path from `knowledge/` on to its state, in order of first appearance, the last state of a repeat.
    pub notes: Vec<(String, NoteState)>,
    pub claims: Vec<Claim>,
    pub parts: Vec<String>,
    pub refs: Vec<RefRow>,
    /// The `REF:` lines that do not parse.
    pub ref_malformed: usize,
}

/// A `REF:` line as the model may write it: after a bullet, indented, in backticks (`_ref_text`).
fn ref_text(line: &str) -> Option<String> {
    let bare = py::strip(line)
        .trim_start_matches(['-', '*', '\u{2022}', ' ', '\t'])
        .replace('`', "");
    let s = py::strip(&bare);
    s.starts_with("REF:").then(|| s.to_owned())
}

/// `_target`: the target a line names, none for an empty or `none` one.
fn target(value: &str) -> Option<String> {
    let value = py::strip(py::strip(value).trim_end_matches('.'));
    (!value.is_empty() && !value.eq_ignore_ascii_case("none")).then(|| value.to_owned())
}

/// `_reported_handle`: a model may write a heading where the brief asks for a handle.
fn reported_handle(value: &str) -> String {
    let value = py::strip(value);
    let value = value.strip_prefix("s:").unwrap_or(value);
    section_handle(value.rsplit('#').next().unwrap_or(""))
}

/// `REF_LINE.match(s)` and `_ref_row`.
fn ref_row(s: &str) -> Option<RefRow> {
    let rest = s.strip_prefix("REF: ")?;
    let (head, rest) = fields(rest, 2)?;
    let (part, digits) = (head[0], head[1]);
    if part.is_empty() || digits.is_empty() || !digits.chars().all(is_digit) {
        return None;
    }
    let (kind, current, tail) = if let Some(after) = rest.strip_prefix("missing") {
        (RefKind::Missing, None, after.strip_prefix(" | ")?)
    } else {
        let (found, tail) = fields(rest.strip_prefix("wrong ")?, 1)?;
        if found[0].is_empty() {
            return None;
        }
        (RefKind::Wrong, target(found[0]), tail)
    };
    // `(?P<target>[^|\n]*?)\s*$`
    (!tail.contains('|')).then(|| RefRow {
        part: reported_handle(part),
        number: Number::of(digits),
        kind,
        current,
        target: target(tail),
    })
}

/// `_refs`: the rows of the `REF:` lines and the count of malformed ones.
fn refs(lines: &[&str]) -> (Vec<RefRow>, usize) {
    let (mut rows, mut malformed) = (Vec::new(), 0);
    for line in lines {
        if let Some(s) = ref_text(line) {
            match ref_row(&s) {
                Some(row) => rows.push(row),
                None => malformed += 1,
            }
        }
    }
    (rows, malformed)
}

/// `CLAIM_LINE.match(line)`.
fn claim(line: &str) -> Option<Claim> {
    let (head, fix) = fields(line, 4)?;
    let [part, start, kind, note] = head[..] else {
        return None;
    };
    (!part.is_empty() && !kind.is_empty()).then(|| Claim {
        part: reported_handle(part),
        start: start.to_owned(),
        kind: kind.to_owned(),
        note: note.to_owned(),
        fix: fix.to_owned(),
    })
}

/// `PARTS_LINE.search(text)`: what follows `PARTS:` and one optional space on the first line that starts so; the
/// line ends at `\n` only, so a carriage return stays.
fn parts_listed(text: &str) -> &str {
    text.split('\n')
        .find_map(|line| {
            let rest = line.strip_prefix("PARTS:")?;
            Some(rest.strip_prefix(' ').unwrap_or(rest))
        })
        .unwrap_or("")
}

/// `_parts`: the handles of the `PARTS:` line and of the claims, without repeats.
fn parts(text: &str, claims: &[Claim]) -> Vec<String> {
    let listed = parts_listed(text)
        .split(',')
        .filter(|h| !py::strip(h).is_empty())
        .map(reported_handle);
    let mut out: Vec<String> = Vec::new();
    for handle in listed.chain(claims.iter().map(|c| c.part.clone())) {
        if !out.contains(&handle) {
            out.push(handle);
        }
    }
    out
}

/// `NOTE_LINE.findall(text)`: `NOTE: <path> used|unused` and nothing but white space after, on a line ended by `\n`.
fn note_line(line: &str) -> Option<(&str, NoteState)> {
    let rest = line.strip_prefix("NOTE: ")?;
    let end = rest.find(py::is_space)?;
    let (path, rest) = rest.split_at(end);
    let rest = rest.strip_prefix(' ')?;
    let (state, tail) = if let Some(tail) = rest.strip_prefix("unused") {
        (NoteState::Unused, tail)
    } else {
        (NoteState::Used, rest.strip_prefix("used")?)
    };
    (!path.is_empty() && tail.chars().all(py::is_space)).then_some((path, state))
}

/// `_note_states`: a note's path is cut to start at `knowledge/` when it holds that.
fn note_states(text: &str) -> Vec<(String, NoteState)> {
    let mut notes: Vec<(String, NoteState)> = Vec::new();
    for (path, state) in text.split('\n').filter_map(note_line) {
        let key = path.find("knowledge/").map_or(path, |at| &path[at..]);
        match notes.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 = state,
            None => notes.push((key.to_owned(), state)),
        }
    }
    notes
}

/// The decimal digits that open `s` and what follows them; none for no digit.
fn digits(s: &str) -> Option<(&str, &str)> {
    let end = s.find(|c: char| !is_digit(c)).unwrap_or(s.len());
    (end > 0).then(|| s.split_at(end))
}

/// `COUNTS.fullmatch(line)`: `COUNTS: checked=N unsupported=M` with an optional `used=U unused=V`; the numbers
/// of the first two.
fn counts(line: &str) -> Option<(Number, Number)> {
    let (checked, rest) = digits(line.strip_prefix("COUNTS: checked=")?)?;
    let (unsupported, rest) = digits(rest.strip_prefix(" unsupported=")?)?;
    let blank = |s: &str| s.chars().all(py::is_space);
    let used = || -> Option<&str> {
        let (_, rest) = digits(rest.strip_prefix(" used=")?)?;
        let (_, rest) = digits(rest.strip_prefix(" unused=")?)?;
        Some(rest)
    };
    (blank(rest) || used().is_some_and(blank))
        .then(|| (Number::of(checked), Number::of(unsupported)))
}

/// `parse_report(path)` for the text of the file the checker wrote (read in text mode: `\r\n` and `\r` are `\n`): its last `COUNTS` line, the `PARTS` line, the claim lines,
/// the `REF:` lines (reference problems, never claims) and the judge's `NOTE` lines. `None` when the `COUNTS` line
/// is not the last non-blank line. A report with no unsupported claim holds only the `COUNTS` line.
#[must_use]
pub fn parse_report(text: &str) -> Option<Report> {
    let text = &py::universal_newlines(text);
    let lines: Vec<&str> = py::splitlines(text)
        .into_iter()
        .filter(|line| !py::strip(line).is_empty())
        .collect();
    let (checked, mut unsupported) = counts(lines.last()?)?;
    let claims: Vec<Claim> = lines
        .iter()
        .filter(|line| ref_text(line).is_none())
        .filter_map(|line| claim(line))
        .collect();
    let (refs, ref_malformed) = refs(&lines);
    if claims.is_empty() && (!refs.is_empty() || ref_malformed > 0) {
        // A checker that counted its reference problems as unsupported lists no claim: nothing is there to fix or
        // delete, and the delete-only step must not run for it.
        unsupported = Number::of("0");
    }
    Some(Report {
        checked,
        unsupported,
        notes: note_states(text),
        parts: parts(text, &claims),
        claims,
        refs,
        ref_malformed,
    })
}

/// `scope_text`: what the scoped second check receives in `{PARTS}`: the fixer's own report of the parts and
/// sentences it changed (the first 2000 characters); when it said nothing usable, the parts and sentence starts the
/// first report listed.
#[must_use]
pub fn scope_text(report: &Report, fixer_answer: &str) -> String {
    let answer = py::strip(fixer_answer);
    if !answer.is_empty() {
        return answer.chars().take(2000).collect();
    }
    if report.claims.is_empty() {
        return report.parts.join(", ");
    }
    report
        .claims
        .iter()
        .map(|c| format!("{}: {}", py::strip(&c.part), py::strip(&c.start)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// `_ref_lines`: the reported `REF:` rows as `mem synthesis refs` proposal lines.
#[must_use]
pub fn ref_lines(refs: &[RefRow]) -> Vec<String> {
    let mut lines = Vec::new();
    for r in refs {
        if let (RefKind::Wrong, Some(current)) = (r.kind, &r.current) {
            lines.push(format!("{} | {} | remove {current}", r.part, r.number));
        }
        if let Some(target) = &r.target {
            lines.push(format!("{} | {} | add {target}", r.part, r.number));
        }
    }
    lines
}
