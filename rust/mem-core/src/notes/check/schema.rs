//! Rules 2 (schema) and 3 (consistency) of `notes/check.py`: each note's frontmatter against its type's schema and
//! the headings its template requires, and the year, author and start month against the file name.

use super::fields::{OPTIONAL, authors_ok, fix, schema};
use super::layout::{literature_name, research_name};
use super::{Context, Problem, key_line};
use crate::files;
use crate::notes::discover::is_unworded;
use crate::notes::meta::get;
use crate::notes::{Note, Stop};
use crate::py;
use crate::py::chars::is_assigned;
use crate::yaml::Value;
use crate::yaml::python::str_of;
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

const BASELINE_HEADING: &str = "Baseline and contribution";

fn required_headings(kind: &str) -> &'static [&'static str] {
    match kind {
        "literature" => &[
            "TL;DR",
            "What the source says",
            "Our interpretation",
            "Relevance",
        ],
        "knowledge" => &["Claim", "Evidence", "Applies when", "Does not apply when"],
        _ => &["Question", "Status", "Findings", "Contents"],
    }
}

/// An empty folder does not count: git does not store it.
fn nonempty_dir(path: &Path) -> bool {
    files::is_dir(path) && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

fn heading_problems(root: &Path, note: &Note, out: &mut Vec<Problem>) {
    let lines: Vec<&str> = note
        .body
        .split('\n')
        .map(|l| l.trim_end_matches(py::is_space))
        .collect();
    let mut position = 0;
    for heading in required_headings(note.kind) {
        let wanted = format!("## {heading}");
        match lines[position..].iter().position(|l| *l == wanted) {
            Some(found) => position += found + 1,
            None => out.push(Problem::new(
                &note.rel,
                note.body_line,
                format!("missing heading '## {heading}': add it in the order of the template"),
            )),
        }
    }
    let folder = root.join(&note.rel);
    let folder = folder.parent().unwrap_or(root);
    let baseline = format!("## {BASELINE_HEADING}");
    if note.kind == "research"
        && !lines.contains(&baseline.as_str())
        && ["code", "results"]
            .iter()
            .any(|d| nonempty_dir(&folder.join(d)))
    {
        out.push(Problem::new(
            &note.rel,
            note.body_line,
            format!(
                "missing heading '## {BASELINE_HEADING}' (required once code/ or results/ exists, spec 5.5): add it, naming the strongest published method that fits our constraints, the change tested against it and the result"
            ),
        ));
    }
}

/// The frontmatter problem that ends a note's checks, if it has one.
fn shape_problem(note: &Note) -> Result<Option<Problem>, Stop> {
    if let Some(error) = &note.error {
        // PyYAML words its own errors; a duplicate key's line is not proven.
        if is_unworded(error)
            || error.starts_with("invalid YAML in frontmatter: found duplicate key ")
        {
            return Err(Stop::Unsupported);
        }
        return Ok(Some(Problem::new(
            &note.rel,
            note.error_line,
            format!("invalid frontmatter ({error}): fix the block at the top of the file"),
        )));
    }
    Ok(match &note.meta {
        Value::Map(_) => None,
        _ => Some(Problem::new(
            &note.rel,
            1,
            "invalid frontmatter (it must be a mapping of fields): rewrite it as key: value lines",
        )),
    })
}

fn field_problems(note: &Note, pairs: &[(Value, Value)], out: &mut Vec<Problem>) {
    let schema = schema(note.kind);
    for (field, _) in schema {
        if get(&note.meta, field).is_none() && !OPTIONAL.contains(field) {
            out.push(Problem::new(
                &note.rel,
                1,
                format!("missing field '{field}': add it to the frontmatter"),
            ));
        }
    }
    for (key, value) in pairs {
        let field = str_of(key);
        let line = key_line(&note.text, &field);
        match schema
            .iter()
            .find(|(name, _)| matches!(key, Value::Str(k) if k == name))
        {
            None => out.push(Problem::new(
                &note.rel,
                line,
                format!("unknown field '{field}': remove it (the schema is closed)"),
            )),
            Some((_, rule)) => {
                if let Some(hint) = fix(*rule, value) {
                    out.push(Problem::new(
                        &note.rel,
                        line,
                        format!("invalid value for '{field}': {hint}"),
                    ));
                }
            }
        }
    }
}

/// Rule 2: frontmatter present, closed schema, typed values, required headings.
pub(super) fn fields(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    for note in context.notes {
        if let Some(problem) = shape_problem(note)? {
            out.push(problem);
            continue;
        }
        if let Value::Map(pairs) = &note.meta {
            field_problems(note, pairs, out);
        }
        heading_problems(context.root, note, out);
    }
    Ok(())
}

/// `slugify`: the ASCII letters and digits of an author name after NFKD, in lower case (Müller -> muller). A character
/// unassigned in Unicode 15.0 is dropped first, as in `synthesis::headings::handle_of`.
pub(in crate::notes) fn slug(name: &str) -> String {
    name.chars()
        .filter(|&c| is_assigned(c))
        .nfkd()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(in crate::notes) fn starts_with_author(tokens: &[&str], first: &str) -> bool {
    (1..=tokens.len()).any(|k| tokens[..k].concat() == first)
}

fn literature(note: &Note, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let name = note.rel.rsplit('/').next().unwrap_or_default();
    if !literature_name(name) {
        return Ok(());
    }
    let parts: Vec<&str> = name.trim_end_matches(".md").split('-').collect();
    let (first, rest) = (parts[1], &parts[2..]);
    let year = &name[..4];
    let kind = if starts_with_author(rest, first) {
        Some("author")
    } else if rest[0] == year {
        Some("year")
    } else {
        None
    };
    if let Some(kind) = kind {
        out.push(Problem::new(
            &note.rel,
            1,
            format!("{kind} repeated in filename: rename to {year}-{first}-<rest>.md"),
        ));
    }
    if let Some(Value::Int(digits)) = get(&note.meta, "year")
        && digits.as_str() != year
    {
        out.push(Problem::new(
            &note.rel,
            key_line(&note.text, "year"),
            format!("year mismatch: set year to {year} or rename the file"),
        ));
    }
    if let Some(authors @ Value::List(names)) = get(&note.meta, "authors")
        && authors_ok(authors)
    {
        let Some(Value::Str(lead)) = names.first() else {
            return Err(Stop::Unsupported);
        };
        if slug(lead) != first {
            out.push(Problem::new(
                &note.rel,
                key_line(&note.text, "authors"),
                format!(
                    "author mismatch: first author must slugify to '{first}'; fix authors or rename the file"
                ),
            ));
        }
    }
    Ok(())
}

fn started(note: &Note, out: &mut Vec<Problem>) {
    let folder = note.rel.split('/').nth(1).unwrap_or_default();
    if let Some(Value::Str(month)) = get(&note.meta, "started")
        && research_name(folder)
        && month != &folder[..7]
    {
        out.push(Problem::new(
            &note.rel,
            key_line(&note.text, "started"),
            format!(
                "started mismatch: set started to \"{}\" or rename the folder",
                &folder[..7]
            ),
        ));
    }
}

/// Rule 3: literature year and author and research start month match the file name.
pub(super) fn consistency(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    for note in context.notes {
        if note.error.is_some() || !matches!(note.meta, Value::Map(_)) {
            continue;
        }
        match note.kind {
            "literature" => literature(note, out)?,
            "research" => started(note, out),
            _ => {}
        }
    }
    Ok(())
}
