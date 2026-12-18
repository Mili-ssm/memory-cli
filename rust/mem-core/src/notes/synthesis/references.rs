//! The references of a part's body (`syntheses/units.py` `_parse`), for an ASCII part with no code: the targets of
//! the relative links into the note folders that belong to a sentence or a table row, and whether any link stands
//! with no sentence before it (an orphan). `sources.rs` needs these two answers to judge a part as
//! `document._unlisted_problems` and `_orphan_problems` do. The spans of the units and of every reference with its
//! place in its sentence are kept too, for the fingerprint and the listing of `mem synthesis integrate --candidates`
//! (`units.units`, `units.fingerprint`).

use super::code::{fence_marker, next_fence, span_end};
use crate::py;
use crate::py::chars::{is_closer, is_word};
use crate::py::quote::unquote;
use std::collections::BTreeMap;

const SOURCES: &str = "Sources:";
const NOTE_FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];
const GAP: &[u8] = b" \t,;";
const MIN_NOTE_PARTS: usize = 2;

/// What the body holds: the targets of its references in order, and whether one has no owner.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    pub targets: Vec<String>,
    pub orphan: bool,
    /// A link target with a `%`: the guards of an edit (`guard.rs`) leave such a part to Python.
    pub unjudged: bool,
    /// A link target with a `%` escape that Python decodes into a `#`: this port does not read it as Python does.
    pub undecodable: bool,
    /// The units in order: `[start, end)` offsets in the text (`Unit.span`).
    pub units: Vec<(usize, usize)>,
    /// Every reference of the body, the orphans too, in the order the parser found them.
    pub refs: Vec<RefSpan>,
    /// The `start` of every reference of `refs` that has no owner.
    pub orphan_starts: Vec<usize>,
    /// The end of the body: the start of the closing `Sources:` line, else the end of the text.
    pub body_end: usize,
}

/// One reference link in the text (`units._Ref`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RefSpan {
    pub start: usize,
    pub end: usize,
    /// End of the label: the label is `text[start + 1..label_end]`.
    pub label_end: usize,
    /// Follows the closing punctuation of its sentence: dropped, not reduced to its label.
    pub trailing: bool,
}

impl RefSpan {
    /// The target of this reference link in `text`: `[label](target)` with `label_end` at the `]`.
    pub(crate) fn target<'a>(&self, text: &'a str) -> &'a str {
        &text[self.label_end + 2..self.end - 1]
    }
}

/// `[label](target)` at `open` (`units._REF_LINK`): where it ends and its target.
pub(super) fn link_at(raw: &str, open: usize) -> Option<(usize, &str)> {
    let close = open + raw[open..].find(']')?;
    let rest = raw[close + 1..].strip_prefix('(')?;
    let length = rest.find(|c: char| c == ')' || py::is_space(c))?;
    (length > 0 && rest[length..].starts_with(')'))
        .then(|| (close + 2 + length + 1, &rest[..length]))
}

/// `units._inline`: the code spans and the links of a line, as (start, end, target of a link); nothing inside one
/// splits or links.
fn inline(raw: &str) -> Vec<(usize, usize, Option<&str>)> {
    let bytes = raw.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'`' => {
                let ticks = bytes[at..].iter().take_while(|b| **b == b'`').count();
                if let Some(end) = span_end(raw, at) {
                    found.push((at, end, None));
                    at = end;
                } else {
                    at += ticks;
                }
            }
            b'[' => match link_at(raw, at) {
                Some((end, target)) => {
                    found.push((at, end, Some(target)));
                    at = end;
                }
                None => at += 1,
            },
            _ => at += 1,
        }
    }
    found
}

/// `units._file_part`: the file of a target, unquoted; `None` where this port does not read the escapes as Python
/// does (a `#` the escape makes: Python cut at the first `#` before it unquoted).
pub(super) fn file_part(target: &str) -> Option<String> {
    let file = unquoted_file(target);
    (!file.contains('#')).then_some(file)
}

/// `units._file_part` as Python computes it: cut at the first `#`, then unquoted, so the result may hold a `#` (from
/// `%23`) or a NUL. A caller that Python feeds the result to a second time applies this again.
pub(crate) fn unquoted_file(target: &str) -> String {
    unquote(target.split('#').next().unwrap_or(""))
}

fn is_undecodable(target: &str) -> bool {
    target.contains('%') && file_part(target).is_none()
}

/// `posixpath.normpath` of a relative path, as its parts.
pub(super) fn normal_parts(path: &str) -> Vec<&str> {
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
pub(crate) fn is_ref(target: &str) -> bool {
    if target.starts_with(['#', '/']) || target.starts_with("mailto:") || has_scheme(target) {
        return false;
    }
    let file = target.split('#').next().unwrap_or("");
    let decoded = unquote(file);
    let parts = normal_parts(&decoded);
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

/// `re.search(r"\w", text)`.
fn has_word(text: &str) -> bool {
    text.chars().any(is_word)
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
    /// Offset of the line in the text.
    base: usize,
    /// Leading white space.
    indent: usize,
    /// Every link by start: where it ends.
    starts: BTreeMap<usize, usize>,
    /// The references by start: where each ends and its target.
    links: BTreeMap<usize, (usize, &'a str)>,
    /// End of the text without trailing space.
    ce: usize,
    /// Whether a link target has a `%` escape.
    percent: bool,
    /// Whether one is [`Found::undecodable`].
    undecodable: bool,
}

impl<'a> Line<'a> {
    fn new(raw: &'a str, base: usize) -> Self {
        let mut starts = BTreeMap::new();
        let mut links = BTreeMap::new();
        let (mut percent, mut undecodable) = (false, false);
        for (open, end, target) in inline(raw) {
            starts.insert(open, end);
            if let Some(target) = target {
                percent |= target.contains('%');
                undecodable |= is_undecodable(target);
                if is_ref(target) {
                    links.insert(open, (end, target));
                }
            }
        }
        let ce = raw.trim_end_matches(py::is_space).len();
        Line {
            raw,
            base,
            indent: raw.len() - raw.trim_start_matches(py::is_space).len(),
            starts,
            links,
            ce,
            percent,
            undecodable,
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

    /// The reference link that starts at `start` (a key of `links`), placed in the text.
    fn span(&self, start: usize, trailing: bool) -> RefSpan {
        let (end, target) = self.links[&start];
        RefSpan {
            start: self.base + start,
            end: self.base + end,
            // `[label](target)`: the label ends before `](`, which the target and its `)` follow.
            label_end: self.base + end - target.len() - 3,
            trailing,
        }
    }

    /// `_Line.colon_intro_head`: where the references start when the rest of the line is `words:` plus only references.
    fn colon_intro_head(&self, lo: usize) -> Option<usize> {
        let (&first, _) = self.links.range(lo..).next()?;
        let mut p = first;
        while p > lo && GAP.contains(&self.at(p - 1)) {
            p -= 1;
        }
        (p > lo
            && self.at(p - 1) == b':'
            && self.only_refs_follow(first)
            && has_word(&self.raw[lo..p]))
        .then_some(first)
    }

    /// `_Line.table_refs`: every reference of a table row; one that follows closing punctuation is trailing.
    fn table_refs(&self) -> Vec<RefSpan> {
        self.links
            .keys()
            .map(|&s| {
                let mut k = s;
                while k > self.indent && GAP.contains(&self.at(k - 1)) {
                    k -= 1;
                }
                let trailing = k > self.indent
                    && self.raw[..k]
                        .chars()
                        .next_back()
                        .is_some_and(|c| matches!(c, '.' | '!' | '?') || is_closer(c));
                self.span(s, trailing)
            })
            .collect()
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
        let closers = self.raw[j..self.ce]
            .chars()
            .take_while(|c| is_closer(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        (j, j + closers)
    }

    /// Whether the punctuation at `k` (run to `j`, closers to `t`) ends the unit that began at `ustart`.
    fn ends_unit(&self, (k, j, t): (usize, usize, usize), ustart: usize) -> bool {
        let space = self.raw[t.min(self.ce)..]
            .chars()
            .next()
            .is_some_and(|c| t < self.ce && py::is_space(c));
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

/// `units._TABLE_SEP` (and a `-` in it): a row of dashes and colons between the cells.
fn is_table_separator(raw: &str) -> bool {
    let row = py::strip(raw);
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    row.split('|').all(|cell| {
        let cell = py::strip(cell);
        let cell = cell.strip_prefix(':').unwrap_or(cell);
        let cell = cell.strip_suffix(':').unwrap_or(cell);
        !cell.is_empty() && cell.bytes().all(|b| b == b'-')
    })
}

/// `units._INTRO_ITEM` at the start of a line: a list item a colon-final line may introduce.
fn is_intro_item(line: &str) -> bool {
    let bytes = line.trim_start_matches([' ', '\t']).as_bytes();
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let mark = if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) {
        1
    } else if digits > 0 && matches!(bytes.get(digits), Some(b'.' | b')')) {
        digits + 1
    } else {
        return false;
    };
    matches!(bytes.get(mark), Some(b' ' | b'\t'))
}

/// Walks the lines of a body, collecting its units, its references and whether one has no owner.
struct Parser<'a> {
    found: Found,
    lines: &'a [&'a str],
    /// The lines of the body: those before a closing `Sources:` line.
    count: usize,
}

impl Parser<'_> {
    fn table(&mut self, line: &Line) {
        if is_table_separator(line.raw) {
            return;
        }
        // a table row is one unit holding every reference of the line
        self.found
            .targets
            .extend(line.targets(0, line.raw.len()).map(str::to_owned));
        self.found.refs.extend(line.table_refs());
        self.found
            .units
            .push((line.base + line.indent, line.base + line.ce));
    }

    /// The references in `[from, to)` of a unit; those from `split` on are trailing.
    fn take(&mut self, line: &Line, (from, to): (usize, usize), split: usize) {
        self.found
            .targets
            .extend(line.targets(from, to).map(str::to_owned));
        self.found.refs.extend(
            line.links
                .range(from..to)
                .map(|(&s, _)| line.span(s, s >= split)),
        );
        self.found.units.push((line.base + from, line.base + to));
    }

    fn orphan(&mut self, line: &Line, start: usize) {
        self.found.orphan = true;
        let span = line.span(start, false);
        self.found.orphan_starts.push(span.start);
        self.found.refs.push(span);
    }

    fn prose(&mut self, i: usize, line: &Line, was_blank: bool) {
        let mut cs = list_mark_end(line.raw);
        if (was_blank || cs > 0)
            && let Some(end) = bold_label_end(line.raw, cs, line.ce)
        {
            // A reference inside a label supports no sentence: it has no owner.
            let inside: Vec<usize> = line.links.range(cs..end).map(|(&s, _)| s).collect();
            for start in inside {
                self.orphan(line, start);
            }
            cs = end;
        }
        let mut pos = line.skip(cs, b" \t");
        while let Some((end, _)) = line.links.get(&pos) {
            self.orphan(line, pos);
            pos = line.skip(*end, GAP);
        }
        let ustart = self.sentences(line, pos);
        self.tail(i, line, ustart);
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
        self.take(line, (ustart, end), t);
        let next = line.skip(end, b" \t");
        (next, next)
    }

    /// Whether the next line with text is a table row or a list item (`_Parser.introduces_block`).
    fn introduces_block(&self, n: usize) -> bool {
        self.lines[n + 1..self.count]
            .iter()
            .find(|line| !py::strip(line).is_empty())
            .is_some_and(|next| {
                next.trim_start_matches(py::is_space).starts_with('|') || is_intro_item(next)
            })
    }

    /// The unit that runs to the end of the line, if it has any word.
    fn tail(&mut self, i: usize, line: &Line, ustart: usize) {
        if ustart >= line.ce || !has_word(&line.raw[ustart..line.ce]) {
            return;
        }
        // A unit that ends in `:` before a table or list closes there: a reference added after the colon
        // must not merge into the unit's own words.
        let split = line
            .colon_intro_head(ustart)
            .filter(|_| self.introduces_block(i))
            .unwrap_or(usize::MAX);
        self.take(line, (ustart, line.ce), split);
    }
}

/// `units._parse` for the references: those of the body of a `text`, whether one is an
/// orphan, and the spans of the units. The body is everything before a closing `Sources:` line.
pub(crate) fn parse(text: &str) -> Found {
    let lines: Vec<&str> = text.split('\n').collect();
    let offsets: Vec<usize> = lines
        .iter()
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some(start)
        })
        .collect();
    let last = lines.iter().rposition(|line| !py::strip(line).is_empty());
    let (count, body_end) = match last {
        Some(at) if lines[at].starts_with(SOURCES) => (at, offsets[at]),
        _ => (lines.len(), text.len()),
    };
    let mut parser = Parser {
        found: Found {
            body_end,
            ..Found::default()
        },
        lines: &lines,
        count,
    };
    let mut previous_blank = true;
    let mut fence = None;
    for (i, raw) in lines[..count].iter().enumerate() {
        let raw = raw.trim_end_matches('\r');
        if let Some(marker) = fence_marker(raw) {
            fence = next_fence(fence, marker);
            previous_blank = false;
            continue;
        }
        if fence.is_some() {
            continue;
        }
        if py::strip(raw).is_empty() {
            previous_blank = true;
            continue;
        }
        let was_blank = std::mem::replace(&mut previous_blank, false);
        let line = Line::new(raw, offsets[i]);
        parser.found.unjudged |= line.percent;
        parser.found.undecodable |= line.undecodable;
        if raw.trim_start_matches(py::is_space).starts_with('|') {
            parser.table(&line);
        } else {
            parser.prose(i, &line, was_blank);
        }
    }
    parser.found
}

#[cfg(test)]
mod tests;
