//! The handoff block an agent writes at the end of a compaction summary (`session/handoff.py`): the instruction that
//! asks for it, its parse, and the mismatches reported against it.
//!
//! Python's `re` and `str` methods are Unicode-aware; this port is exact for them except where the answer needs a
//! character class it has no table for: whether a non-ASCII character is a `\w` one. That one case is [`Undecided`] and
//! the caller hands the input to Python.

use crate::files::resolve;
use std::path::{Path, PathBuf};

/// `handoff.INSTRUCTION`.
pub const INSTRUCTION: &str = "End the summary with this block, one line per field, so the next context resumes from it:
HANDOFF
task: <the task in progress, in one sentence>
state: <what is done>
next: <the next step>
verified: <what a check or the owner confirmed>
unverified: <what is claimed but not checked>
plan: <path of the active plan file, or \"no plan\">
Before the block, list every decision, constraint, pitfall or finding of this session that was not yet recorded with mem remember, one per line, each line starting with \"not yet recorded:\", so that the next context can record them.";

/// `FIELDS`.
pub const FIELDS: [&str; 6] = ["task", "state", "next", "verified", "unverified", "plan"];

const MARKER_STRIP: &str = "#*->`: \t";
const UNRECORDED: &str = "not yet recorded:";
const NO_BLOCK: &str = "The summary has no handoff block: state the task, its state and the next step before you continue.";
const MAX_VALUE: usize = 500;
const MARKER_LINE: usize = 40;
const MAX_TOKEN: usize = 60;

/// The input needs a `\w` answer for a character this port cannot give: Python reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undecided;

/// The fields found, in the order found, keyed by their lower-cased name (a name spelled with a character that only
/// `re.IGNORECASE` equates to a letter is kept as spelled, as Python does).
pub type Found = Vec<(String, String)>;

/// `str.isspace` (and `\s`) of a character.
#[must_use]
pub fn is_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | '\x1c'..='\x1f' | ' ' | '\u{85}' | '\u{a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// `str.strip()`.
fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `str.splitlines()`: breaks at `\n`, `\r`, `\r\n`, `\v`, `\f`, `\x1c`-`\x1e`, `\x85`, ` ` and ` `.
#[must_use]
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            lines.push(&text[start..at]);
            start = at + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
                start += 1;
                chars.next();
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Whether `c` is the ASCII letter `letter` (lower case) under `re.IGNORECASE`: its simple lower case, plus the
/// letters `re` equates (`ı` and `İ` with `i`, `ſ` with `s`, the Kelvin sign with `k`).
fn is_letter(c: char, letter: char) -> bool {
    c.to_ascii_lowercase() == letter
        || matches!(
            (letter, c),
            ('i', '\u{131}' | '\u{130}') | ('s', '\u{17f}') | ('k', '\u{212a}')
        )
}

/// `\w` of the character after a match: `Ok(false)` at the end. A non-ASCII character is decided only where its
/// class is sure (a space or a symbol is not a word character; a Latin, Greek or Cyrillic letter is).
fn is_word(next: Option<char>) -> Result<bool, Undecided> {
    let Some(c) = next else { return Ok(false) };
    if c.is_ascii() {
        return Ok(c.is_ascii_alphanumeric() || c == '_');
    }
    if is_space(c) || !c.is_alphanumeric() {
        return Ok(false);
    }
    if matches!(c, '\u{c0}'..='\u{24f}' | '\u{370}'..='\u{52f}') {
        return Ok(true);
    }
    Err(Undecided)
}

/// The text after `word` when `text` starts with it, letter by letter under `re.IGNORECASE`; `word` is lower case ASCII.
fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let mut chars = text.chars();
    for letter in word.chars() {
        if !is_letter(chars.next()?, letter) {
            return None;
        }
    }
    Some(chars.as_str())
}

/// `has_marker`: a short line (a heading or label) names the handoff.
#[must_use]
pub fn has_marker(summary: &str) -> bool {
    split_lines(summary).into_iter().any(|line| {
        line.to_lowercase().contains("handoff") && strip(line).chars().count() <= MARKER_LINE
    })
}

fn marker_index(lines: &[&str]) -> Option<usize> {
    lines.iter().rposition(|line| {
        line.trim_matches(|c| MARKER_STRIP.contains(c))
            .to_lowercase()
            == "handoff"
    })
}

/// `_field_of`: the field a line sets.
fn field_of(line: &str) -> Option<(String, String)> {
    if line.trim_start_matches(is_space).starts_with("```") {
        return None;
    }
    let rest = line.trim_start_matches(|c| is_space(c) || matches!(c, '-' | '*' | '>'));
    let (name, after) = FIELDS
        .iter()
        .find_map(|name| Some((*name, after_word(rest, name)?)))?;
    let spelled: String = rest.chars().take(name.chars().count()).collect();
    let after = after.strip_prefix("**").unwrap_or(after);
    let after = after.trim_start_matches(is_space).strip_prefix(':')?;
    let after = after.strip_prefix("**").unwrap_or(after);
    let value = strip(after.trim_start_matches(is_space));
    if value.starts_with('<') && value.ends_with('>') && value.contains(' ') {
        return None; // an echoed template placeholder is a phrase; <docs/p.md> is a path
    }
    Some((
        spelled.to_lowercase(),
        value.chars().take(MAX_VALUE).collect(),
    ))
}

/// `parse`: the fields after the last handoff marker; none without a marker. The first spelling of a field wins.
#[must_use]
pub fn parse(summary: &str) -> Found {
    let lines = split_lines(summary);
    let Some(marker) = marker_index(&lines) else {
        return Vec::new();
    };
    let mut found: Found = Vec::new();
    for (name, value) in lines[marker + 1..].iter().filter_map(|line| field_of(line)) {
        if !found.iter().any(|(known, _)| *known == name) {
            found.push((name, value));
        }
    }
    found
}

/// A field's value.
#[must_use]
pub fn field<'a>(found: &'a Found, name: &str) -> &'a str {
    found
        .iter()
        .find(|(known, _)| known == name)
        .map_or("", |(_, value)| value)
}

/// `_NONE.match(rest)`: "none", "none.", "none (all recorded)" say none; "none of the caches" is an item.
fn says_none(rest: &str) -> Result<bool, Undecided> {
    let rest = rest.trim_start_matches(|c| is_space(c) || matches!(c, '*' | '`' | '(' | '['));
    let Some(after) = after_word(rest, "none").or_else(|| after_word(rest, "nothing")) else {
        return Ok(false);
    };
    if is_word(after.chars().next())? {
        return Ok(false);
    }
    let after = after.trim_start_matches(|c| is_space(c) || matches!(c, '*' | '`' | ')' | ']'));
    Ok(after.chars().next().is_none_or(|c| {
        matches!(
            c,
            '.' | ':' | ';' | ',' | '!' | '(' | '-' | '\u{2013}' | '\u{2014}'
        )
    }))
}

/// `unrecorded`: how many "not yet recorded:" items the summary lists.
///
/// # Errors
/// [`Undecided`] when an item's text needs a `\w` answer this port lacks.
pub fn unrecorded(summary: &str) -> Result<usize, Undecided> {
    let mut count = 0;
    let mut in_list = false;
    for line in split_lines(summary) {
        let stripped = strip(line);
        let head = stripped.trim_start_matches(['-', '*', ' ', '\t']);
        if head.to_lowercase().starts_with(UNRECORDED) {
            let cut = head
                .char_indices()
                .nth(UNRECORDED.len())
                .map_or(head.len(), |(at, _)| at);
            let rest = head[cut..].trim_matches(['*', '`', ' ', '\t']);
            if !rest.is_empty() && !says_none(rest)? {
                count += 1;
            }
            in_list = rest.is_empty(); // only a bare header opens a list; "none" closes it
        } else if in_list && matches!(stripped.chars().next(), Some('-' | '*')) {
            count += 1;
        } else {
            in_list = false;
        }
    }
    Ok(count)
}

/// `_plan_token`: the first run of characters but spaces and ``'"`[]()<>,;*`` that ends in `.md` and is not followed by a
/// word character, in a value that is no URL.
fn plan_token(value: &str) -> Result<Option<String>, Undecided> {
    let chars: Vec<char> = value.chars().take(MAX_VALUE).collect();
    if chars.windows(3).any(|w| w == [':', '/', '/']) {
        return Ok(None);
    }
    let in_token = |c: char| !(is_space(c) || "'\"`[]()<>,;*".contains(c));
    for start in 0..chars.len() {
        if !in_token(chars[start]) {
            continue;
        }
        let end = start + chars[start..].iter().take_while(|c| in_token(**c)).count();
        for dot in (start + 1..end.saturating_sub(2)).rev() {
            if chars[dot] == '.' && is_letter(chars[dot + 1], 'm') && is_letter(chars[dot + 2], 'd')
            {
                let stop = dot + 3;
                if !is_word(chars.get(stop).copied())? {
                    return Ok(Some(chars[start..stop].iter().collect()));
                }
            }
        }
    }
    Ok(None)
}

/// `names_plan`: whether a plan value names a markdown file.
///
/// # Errors
/// [`Undecided`] as [`unrecorded`].
pub fn names_plan(value: &str) -> Result<bool, Undecided> {
    Ok(plan_token(value)?.is_some())
}

fn project_root(cwd: &Path) -> PathBuf {
    let cwd = resolve(cwd);
    cwd.ancestors()
        .find(|dir| std::fs::symlink_metadata(dir.join(".git")).is_ok())
        .map_or_else(|| cwd.clone(), Path::to_path_buf)
}

/// `_accepts`: whether this candidate ends the search with no mismatch to report.
fn accepts(root: &Path, candidate: &str, token: &str) -> bool {
    let target = resolve(&root.join(candidate)); // an absolute candidate replaces the root
    if target != root && !target.starts_with(root) {
        return candidate == token;
    }
    target.is_file()
}

/// `mismatches`: the lines to print for the fields found; the plan file is looked for from the project root of `cwd`.
/// Reads the file system on Unix paths only (the caller hands a Windows call to Python).
///
/// # Errors
/// [`Undecided`] as [`unrecorded`]; also for a plan value with a NUL (Python's `ValueError` path).
pub fn mismatches(found: &Found, cwd: &Path) -> Result<Vec<String>, Undecided> {
    if found.is_empty() {
        return Ok(vec![NO_BLOCK.to_owned()]);
    }
    let plan: String = field(found, "plan").chars().take(MAX_VALUE).collect();
    let Some(token) = plan_token(&plan)? else {
        return Ok(Vec::new());
    };
    if plan.contains('\0') {
        return Err(Undecided);
    }
    let root = project_root(cwd);
    let trimmed = plan.trim_matches(['\'', '"', '`', '*', ' ', '\t']);
    if [token.as_str(), trimmed]
        .iter()
        .any(|candidate| accepts(&root, candidate, &token))
    {
        return Ok(Vec::new());
    }
    let shown: String = token.chars().take(MAX_TOKEN).collect();
    Ok(vec![format!(
        "The handoff names a plan file that does not exist: {shown}. Find the plan before you continue."
    )])
}

#[cfg(test)]
mod tests;
