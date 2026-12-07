//! What `mem show` prints for a note: `commands.read.show` and the helpers under it (`_show_note`, `_headings`,
//! `_sections`, `_outline_ranges`, `_key_facts`).

use super::discover::{read_text, split};
use crate::py;
use crate::yaml::Value;
use crate::yaml::python;

/// How a note body is rendered: whole, as an outline (with line ranges) or as chosen sections.
#[derive(Debug, Clone, Default)]
pub struct Mode {
    pub sections: Vec<String>,
    pub outline: bool,
    pub ranges: bool,
}

const SECTION_LEVEL: usize = 2;

/// `str.casefold`: the full case folding of Unicode `CaseFolding.txt` (statuses C and F).
fn casefold(text: &str) -> String {
    caseless::default_case_fold_str(text)
}

fn words(text: &str) -> usize {
    text.split(py::is_space).filter(|w| !w.is_empty()).count()
}

/// Per line: whether it is a fence line or inside a fenced code block (`links._in_fence`).
pub(super) fn in_fence(lines: &[&str]) -> Vec<bool> {
    /// The run of backticks or tildes of an opening fence (up to three leading spaces), else `None`.
    fn fence(line: &str) -> Option<&str> {
        let rest = line.trim_start_matches(' ');
        if line.len() - rest.len() > 3 {
            return None;
        }
        let first = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let run = rest.len() - rest.trim_start_matches(first).len();
        (run >= 3).then(|| &rest[..run])
    }
    let mut flags = Vec::with_capacity(lines.len());
    let mut open: Option<&str> = None;
    for line in lines {
        let found = fence(line);
        match open {
            None => {
                open = found;
                flags.push(open.is_some());
            }
            Some(current) => {
                if let Some(run) = found
                    && run.starts_with(&current[..1])
                    && run.len() >= current.len()
                    && py::strip(line) == run
                {
                    open = None;
                }
                flags.push(true);
            }
        }
    }
    flags
}

/// `(0-based index, level)` of each Markdown heading outside fenced code: `#` to `####`, then blank, then a
/// character that is not whitespace.
fn headings(lines: &[&str]) -> Vec<(usize, usize)> {
    let fenced = in_fence(lines);
    lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !fenced[*i])
        .filter_map(|(i, line)| {
            let level = line.chars().take_while(|c| *c == '#').count();
            let rest = &line[level..];
            let blanks = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let heading = (1..=4).contains(&level)
                && blanks > 0
                && rest[blanks..]
                    .chars()
                    .next()
                    .is_some_and(|c| !py::is_space(c));
            heading.then_some((i, level))
        })
        .collect()
}

fn section_names(lines: &[&str]) -> Vec<(usize, String)> {
    headings(lines)
        .into_iter()
        .filter(|(_, level)| *level == SECTION_LEVEL)
        .map(|(i, _)| (i, casefold(py::strip(&lines[i][2..]))))
        .collect()
}

/// The requested `## ` sections in the note's order, then a message per absent one.
fn sections(lines: &[&str], wanted: &[String]) -> Vec<String> {
    let h2 = section_names(lines);
    let keys: Vec<String> = wanted.iter().map(|w| casefold(py::strip(w))).collect();
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for (n, (start, key)) in h2.iter().enumerate() {
        if keys.contains(key) {
            seen.push(key.clone());
            let end = h2.get(n + 1).map_or(lines.len(), |next| next.0);
            out.extend(lines[*start..end].iter().map(|l| (*l).to_owned()));
        }
    }
    for (w, key) in wanted.iter().zip(&keys) {
        if !seen.contains(key) {
            out.push(format!("(no section \"{w}\")"));
        }
    }
    out
}

fn lead_sections(note_type: &str) -> Option<&'static [&'static str]> {
    match note_type {
        "knowledge" => Some(&["Claim", "Does not apply when"]),
        "literature" => Some(&["TL;DR"]),
        "research" => Some(&["Question"]),
        _ => None,
    }
}

/// Replaces `conclusion` by the note type's lead sections that exist; other kinds get their first `## `.
fn expand_conclusion(note_type: &str, lines: &[&str], wanted: &[String]) -> Vec<String> {
    let present: Vec<String> = headings(lines)
        .into_iter()
        .filter(|(_, level)| *level == SECTION_LEVEL)
        .map(|(i, _)| py::strip(&lines[i][2..]).to_owned())
        .collect();
    let names: Vec<String> = lead_sections(note_type).map_or_else(
        || present.iter().take(1).cloned().collect(),
        |names| names.iter().map(|n| (*n).to_owned()).collect(),
    );
    let folded: Vec<String> = present.iter().map(|p| casefold(p)).collect();
    let lead: Vec<String> = names
        .into_iter()
        .filter(|n| folded.contains(&casefold(n)))
        .collect();
    wanted
        .iter()
        .flat_map(|s| {
            if casefold(py::strip(s)) == "conclusion" && !lead.is_empty() {
                lead.clone()
            } else {
                vec![s.clone()]
            }
        })
        .collect()
}

/// `<start>-<end><TAB><words>w<TAB><heading>` per heading; a section ends before the next heading of its level or
/// higher.
fn outline_ranges(lines: &[&str], body_line: usize) -> Vec<String> {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].is_empty() {
        end -= 1;
    }
    let lines = &lines[..end];
    let heads = headings(lines);
    heads
        .iter()
        .enumerate()
        .map(|(n, (i, level))| {
            let stop = heads[n + 1..]
                .iter()
                .find(|(_, lv)| lv <= level)
                .map_or(lines.len(), |(j, _)| *j);
            let count: usize = lines[*i..stop].iter().map(|l| words(l)).sum();
            format!(
                "{}-{}\t{count}w\t{}",
                body_line + i,
                body_line + stop - 1,
                lines[*i]
            )
        })
        .collect()
}

pub(super) fn get<'a>(meta: &'a Value, key: &str) -> Option<&'a Value> {
    match meta {
        Value::Map(pairs) => pairs
            .iter()
            .find(|(k, _)| matches!(k, Value::Str(s) if s == key))
            .map(|(_, v)| v),
        _ => None,
    }
}

/// One line of the fields an agent needs to judge a note; missing fields are left out.
pub(super) fn key_facts(note_type: &str, meta: &Value) -> Option<String> {
    let keys: &[&str] = match note_type {
        "knowledge" => &["confidence", "updated", "level"],
        "literature" => &["year", "kind", "url", "level"],
        "research" => &["status", "started"],
        _ => return None,
    };
    if !matches!(meta, Value::Map(_)) {
        return None;
    }
    let flag = if note_type == "knowledge" && get(meta, "disputed").is_some_and(python::truthy) {
        " [disputed]"
    } else {
        ""
    };
    let facts: Vec<String> = keys
        .iter()
        .filter_map(|k| {
            let value = get(meta, k).filter(|v| **v != Value::Null)?;
            let tail = if *k == "confidence" { flag } else { "" };
            Some(format!("{k}: {}{tail}", python::str_of(value)))
        })
        .collect();
    (!facts.is_empty()).then(|| facts.join(" \u{b7} "))
}

/// The lead section of a note, indented, for the `summary` detail of `mem find`: `Claim` or `TL;DR`, else the first
/// `## ` section.
pub(super) fn summary_lines(note_type: &str, body: &[&str]) -> Vec<String> {
    let lead = match note_type {
        "knowledge" => Some("Claim".to_owned()),
        "literature" => Some("TL;DR".to_owned()),
        _ => headings(body)
            .into_iter()
            .find(|(_, level)| *level == SECTION_LEVEL)
            .map(|(i, _)| py::strip(&body[i][2..]).to_owned()),
    };
    let Some(lead) = lead else {
        return Vec::new();
    };
    sections(body, &[lead])
        .into_iter()
        .skip(1)
        .filter(|line| !py::strip(line).is_empty())
        .map(|line| format!("  {line}"))
        .collect()
}

fn header(note_type: &str, meta: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(Value::Str(by)) = get(meta, "superseded_by") {
        out.push(format!("superseded by: {by}"));
    }
    if let Some(facts) = key_facts(note_type, meta) {
        out.push(facts);
    }
    if let Some(Value::Str(part)) = get(meta, "part_of") {
        out.push(format!(
            "part of: s:{part} (extended version: mem show s:{part})"
        ));
    }
    out
}

fn body_lines(note_type: &str, body: &str, body_line: usize, mode: &Mode) -> Vec<String> {
    let lines: Vec<&str> = body.split('\n').collect();
    if mode.outline && mode.ranges {
        return outline_ranges(&lines, body_line);
    }
    if mode.outline {
        return headings(&lines)
            .into_iter()
            .map(|(i, _)| format!("{}: {}", body_line + i, lines[i]))
            .collect();
    }
    if !mode.sections.is_empty() {
        return sections(
            &lines,
            &expand_conclusion(note_type, &lines, &mode.sections),
        );
    }
    lines.iter().map(|l| (*l).to_owned()).collect()
}

/// The output block of the note at `path` (`rel` below the root) and whether its file could be read.
#[must_use]
pub fn note_block(path: &std::path::Path, rel: &str, mode: &Mode) -> (String, bool) {
    let note_type = rel.split('/').next().unwrap_or("");
    let text = match read_text(path) {
        Ok(text) => text,
        Err(error) => return (format!("== {rel}\n({error})"), false),
    };
    let (meta, body, body_line) = match split(&text) {
        Ok(parts) => parts,
        Err(_) => (Value::Null, text, 1),
    };
    let mut out = vec![format!("== {rel}")];
    out.extend(header(note_type, &meta));
    out.extend(body_lines(note_type, &body, body_line, mode));
    (out.join("\n").trim_end_matches('\n').to_owned(), true)
}

#[cfg(test)]
mod tests;
