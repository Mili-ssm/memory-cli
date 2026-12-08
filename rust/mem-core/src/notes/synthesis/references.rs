//! The references of a part's body (`syntheses/units.py` `_parse`), for an ASCII part with no code: the targets of
//! the relative links into the note folders that belong to a sentence or a table row, and whether any link stands
//! with no sentence before it (an orphan). `sources.rs` needs these two answers to judge a part as
//! `document._unlisted_problems` and `_orphan_problems` do; the units themselves are not kept.

use crate::py;
use std::collections::BTreeMap;

const SOURCES: &str = "Sources:";
const NOTE_FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];
const GAP: &[u8] = b" \t,;";
const CLOSERS: &[u8] = b"\"')]";
const MIN_NOTE_PARTS: usize = 2;

/// What the body holds: the targets of its references in order, and whether one has no owner.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    pub targets: Vec<String>,
    pub orphan: bool,
    /// A link target with a `%` escape: Python reads it unquoted, which this port does not.
    pub unjudged: bool,
}

/// `[label](target)` at `open` (`units._REF_LINK`): where it ends and its target.
fn link_at(raw: &str, open: usize) -> Option<(usize, &str)> {
    let close = open + raw[open..].find(']')?;
    let rest = raw[close + 1..].strip_prefix('(')?;
    let length = rest.find(|c: char| c == ')' || py::is_space(c))?;
    (length > 0 && rest[length..].starts_with(')'))
        .then(|| (close + 2 + length + 1, &rest[..length]))
}

/// `posixpath.normpath` of a relative path, as its parts.
fn normal_parts(path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts
}

/// `units._is_ref`: a relative link into a note folder (the folders may be reached through leading `..`).
fn is_ref(target: &str) -> bool {
    if target.starts_with(['#', '/']) || target.starts_with("mailto:") || has_scheme(target) {
        return false;
    }
    let file = target.split('#').next().unwrap_or("");
    let parts = normal_parts(file);
    let parts: Vec<&str> = parts.into_iter().skip_while(|p| *p == "..").collect();
    parts.len() >= MIN_NOTE_PARTS
        && NOTE_FOLDERS.contains(&parts[0])
        && parts
            .last()
            .is_some_and(|last| last.as_bytes().ends_with(b".md")) // exactly: `str.endswith`
}

/// `units._SCHEME` at the start of a target.
fn has_scheme(target: &str) -> bool {
    let mut chars = target.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))) == Some(':')
}

fn has_word(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `units._ABBREVIATION`: the text ends with `e.g`, `i.e`, `et al`, `vs` or `cf` as a word of its own.
fn ends_in_abbreviation(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["e.g", "i.e", "et al", "vs", "cf"].iter().any(|word| {
        lower.strip_suffix(word).is_some_and(|before| {
            before
                .chars()
                .next_back()
                .is_none_or(|c| py::is_space(c) || c == '(' || c == '[')
        })
    })
}

/// End of the list mark, quote marks and heading hashes that open a line (`units._LIST_MARK`).
fn list_mark_end(raw: &str) -> usize {
    let bytes = raw.as_bytes();
    let mut at = 0;
    while bytes.get(at) == Some(&b'>') {
        at += 1;
        while raw[at..].starts_with(py::is_space) {
            at += raw[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    let blanks = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count()
    };
    let digits = bytes[at..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let hashes = bytes[at..].iter().take_while(|b| **b == b'#').count();
    let marker = if matches!(bytes.get(at), Some(b'-' | b'*' | b'+')) {
        1
    } else if digits > 0 && matches!(bytes.get(at + digits), Some(b'.' | b')')) {
        digits + 1
    } else if (1..=6).contains(&hashes) {
        hashes
    } else {
        return at;
    };
    match blanks(at + marker) {
        0 => at,
        n => at + marker + n,
    }
}

/// `units._BOLD_LABEL` matched at `from`, in the line cut at `ce`: where the label `**What it is.**` ends.
fn bold_label_end(raw: &str, from: usize, ce: usize) -> Option<usize> {
    let line = raw.get(..ce).filter(|_| from <= ce)?;
    let run = line[from..].strip_prefix("**")?;
    let length = run.find('*').unwrap_or(run.len());
    let last = run[..length].chars().next_back()?;
    let close = from + 2 + length;
    (matches!(last, '.' | '!' | '?' | ':') && line[close..].starts_with("**")).then_some(())?;
    let end = close + 2;
    (end >= ce || line[end..].starts_with(py::is_space)).then_some(end)
}

/// One prose or table line: its links (the references among them) and the scans over them (`units._Line`).
struct Line<'a> {
    raw: &'a str,
    /// Every link by start: where it ends.
    starts: BTreeMap<usize, usize>,
    /// The references by start: where each ends and its target.
    links: BTreeMap<usize, (usize, &'a str)>,
    /// End of the text without trailing space.
    ce: usize,
    /// Whether a link target has a `%` escape.
    percent: bool,
}

impl<'a> Line<'a> {
    fn new(raw: &'a str) -> Self {
        let mut starts = BTreeMap::new();
        let mut links = BTreeMap::new();
        let mut at = 0;
        let mut percent = false;
        while let Some(open) = raw[at..].find('[').map(|n| n + at) {
            match link_at(raw, open) {
                Some((end, target)) => {
                    percent |= target.contains('%');
                    starts.insert(open, end);
                    if is_ref(target) {
                        links.insert(open, (end, target));
                    }
                    at = end;
                }
                None => at = open + 1,
            }
        }
        let ce = raw.trim_end_matches(py::is_space).len();
        Line {
            raw,
            starts,
            links,
            ce,
            percent,
        }
    }

    fn at(&self, p: usize) -> u8 {
        self.raw.as_bytes()[p]
    }

    fn skip(&self, mut p: usize, chars: &[u8]) -> usize {
        while p < self.ce && chars.contains(&self.at(p)) {
            p += 1;
        }
        p
    }

    fn targets(&self, from: usize, to: usize) -> impl Iterator<Item = &'a str> + '_ {
        self.links.range(from..to).map(|(_, (_, target))| *target)
    }

    /// Whether only references follow `p` on the line (`et al.` ends a unit then).
    fn only_refs_follow(&self, p: usize) -> bool {
        let mut p = self.skip(p, GAP);
        if p >= self.ce || !self.links.contains_key(&p) {
            return false;
        }
        while let Some((end, _)) = self.links.get(&p) {
            p = self.skip(*end, GAP);
        }
        p >= self.ce
    }

    /// `(end of the run of `.!?` at k, end of the closers after it)`.
    fn punct_end(&self, k: usize) -> (usize, usize) {
        let j = self.skip(k + 1, b".!?");
        (j, self.skip(j, CLOSERS))
    }

    /// Whether the punctuation at `k` (run to `j`, closers to `t`) ends the unit that began at `ustart`.
    fn ends_unit(&self, (k, j, t): (usize, usize, usize), ustart: usize) -> bool {
        let space = t < self.ce && py::is_space(char::from(self.at(t)));
        if !(t >= self.ce || space || self.links.contains_key(&t)) {
            return false;
        }
        let abbreviation = self.at(k) == b'.'
            && j == k + 1
            && ends_in_abbreviation(&self.raw[ustart..k])
            && !self.only_refs_follow(t);
        !abbreviation
    }

    /// The end of a unit whose punctuation ends at `t`: the references that follow it belong to it.
    fn unit_end(&self, t: usize) -> usize {
        let mut end = t;
        while let Some((next, _)) = self.links.get(&self.skip(end, GAP)) {
            end = *next;
        }
        end
    }
}

/// Walks the lines of a body, collecting the references of its units and whether a reference has no owner.
#[derive(Default)]
struct Parser {
    found: Found,
}

impl Parser {
    fn prose(&mut self, line: &Line, was_blank: bool) {
        let mut cs = list_mark_end(line.raw);
        if (was_blank || cs > 0)
            && let Some(end) = bold_label_end(line.raw, cs, line.ce)
        {
            // A reference inside a label supports no sentence: it has no owner.
            self.found.orphan |= line.targets(cs, end).next().is_some();
            cs = end;
        }
        let mut pos = line.skip(cs, b" \t");
        while let Some((end, _)) = line.links.get(&pos) {
            self.found.orphan = true;
            pos = line.skip(*end, GAP);
        }
        let ustart = self.sentences(line, pos);
        self.tail(line, ustart);
    }

    /// Records the units that end before the end of the line; returns where the unfinished one starts.
    fn sentences(&mut self, line: &Line, pos: usize) -> usize {
        let (mut ustart, mut k) = (pos, pos);
        while k < line.ce {
            if let Some(end) = line.starts.get(&k) {
                k = *end;
            } else if !b".!?".contains(&line.at(k)) {
                k += 1;
            } else {
                (k, ustart) = self.sentence(line, k, ustart);
            }
        }
        ustart
    }

    /// The punctuation at `k`: where to scan on and where the next unit starts.
    fn sentence(&mut self, line: &Line, k: usize, ustart: usize) -> (usize, usize) {
        let (j, t) = line.punct_end(k);
        if !line.ends_unit((k, j, t), ustart) {
            return (j, ustart);
        }
        if !has_word(&line.raw[ustart..k]) {
            let next = line.skip(t, b" \t");
            return (next, next);
        }
        let end = line.unit_end(t);
        self.found
            .targets
            .extend(line.targets(ustart, end).map(str::to_owned));
        let next = line.skip(end, b" \t");
        (next, next)
    }

    /// The unit that runs to the end of the line, if it has any word.
    fn tail(&mut self, line: &Line, ustart: usize) {
        if ustart < line.ce && has_word(&line.raw[ustart..line.ce]) {
            self.found
                .targets
                .extend(line.targets(ustart, line.ce).map(str::to_owned));
        }
    }
}

/// `units._parse` for the references: those of the body of an ASCII `text` with no code, and whether one is an
/// orphan. The body is everything before a closing `Sources:` line.
pub(super) fn parse(text: &str) -> Found {
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.iter().rposition(|line| !py::strip(line).is_empty());
    let count = match last {
        Some(at) if lines[at].starts_with(SOURCES) => at,
        _ => lines.len(),
    };
    let mut parser = Parser::default();
    let mut previous_blank = true;
    for raw in &lines[..count] {
        if py::strip(raw).is_empty() {
            previous_blank = true;
            continue;
        }
        let was_blank = std::mem::replace(&mut previous_blank, false);
        let line = Line::new(raw);
        parser.found.unjudged |= line.percent;
        if raw.trim_start_matches(py::is_space).starts_with('|') {
            // a table row is one unit holding every reference of the line
            parser
                .found
                .targets
                .extend(line.targets(0, raw.len()).map(str::to_owned));
        } else {
            parser.prose(&line, was_blank);
        }
    }
    parser.found
}

#[cfg(test)]
mod tests;
