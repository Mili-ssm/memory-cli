//! `mem index`: the generated blocks of the folder READMEs (`notes/index.py`). Every README is rendered and checked
//! first, so a refused README leaves the store as it was. Once all were accepted they are written one by one, as in
//! Python: a write error (permissions, a full disk) can leave the earlier READMEs already written.

use super::check::Problem;
use super::discover::{Overlay, discover_notes, discover_notes_over, normalized, read_text};
use super::meta::get;
use super::topics::Topics;
use super::{Note, Stop};
use crate::files;
use crate::platform::safe_io;
use crate::yaml::Value;
use crate::yaml::python;
use std::path::{Path, PathBuf};

const INDEX_START: &str = "<!-- hub:index:start -->";
const INDEX_END: &str = "<!-- hub:index:end -->";
const FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];
const NO_ENTRIES: &str = "\n_No entries yet._\n";
const BAD_MARKERS: &str = "index markers must be exactly one start marker followed by one end marker: remove the stray or duplicated markers";

fn columns(folder: &str) -> &'static [&'static str] {
    match folder {
        "literature" => &["Year", "Title", "Kind", "Level", "Topics"],
        "knowledge" => &["Claim", "Confidence", "Level", "Topics"],
        _ => &["Started", "Title", "Status", "Topics"],
    }
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

/// `str(meta.get(key, default))`.
fn field(meta: &Value, key: &str, default: &str) -> String {
    get(meta, key).map_or_else(|| default.to_owned(), python::str_of)
}

/// A note's path split into its domain folder and file name (`kind/<domain>/<name>`).
fn parts(rel: &str) -> (&str, &str) {
    let mut it = rel.split('/').skip(1);
    (it.next().unwrap_or_default(), it.next().unwrap_or_default())
}

struct Row {
    /// The literature sort key, `-year` for an integer year, else 0.
    year: i128,
    started: String,
    name: String,
    cells: Vec<String>,
}

fn listed_topics(meta: &Value) -> Vec<&str> {
    match get(meta, "topics") {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|t| match t {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn row(note: &Note, topics: &Topics) -> Result<Row, Stop> {
    let meta = &note.meta;
    let mut leaves = topics.leaves(&listed_topics(meta));
    leaves.sort_unstable();
    let topic_cell = cell(&leaves.join(", "));
    let (domain, name) = parts(&note.rel);
    let superseded = get(meta, "superseded_by").is_some_and(|v| *v != Value::Null);
    let mut row = Row {
        year: 0,
        started: String::new(),
        name: name.to_owned(),
        cells: Vec::new(),
    };
    let link = match note.kind {
        "literature" => {
            let year = get(meta, "year");
            row.year = match year {
                Some(Value::Int(digits)) => {
                    -digits.parse::<i128>().map_err(|_| Stop::Unsupported)?
                }
                Some(Value::Bool(b)) => -i128::from(*b),
                _ => 0,
            };
            let link = format!("[{}]({name})", cell(&field(meta, "title", name)));
            row.cells = vec![
                cell(&match year {
                    None | Some(Value::Null) => String::new(),
                    Some(value) => python::str_of(value),
                }),
                link,
                cell(&field(meta, "kind", "")),
                cell(&field(meta, "level", "")),
                topic_cell,
            ];
            1
        }
        "knowledge" => {
            let link = format!("[{}]({name})", cell(&field(meta, "claim", name)));
            row.cells = vec![
                link,
                cell(&field(meta, "confidence", "")),
                cell(&field(meta, "level", "")),
                topic_cell,
            ];
            0
        }
        _ => {
            domain.clone_into(&mut row.name);
            row.started = field(meta, "started", "");
            let link = format!(
                "[{}]({domain}/README.md)",
                cell(&field(meta, "title", domain))
            );
            row.cells = vec![
                cell(&row.started),
                link,
                cell(&field(meta, "status", "")),
                topic_cell,
            ];
            1
        }
    };
    if superseded {
        row.cells[link].push_str(" (superseded)");
    }
    Ok(row)
}

fn table(folder: &str, mut rows: Vec<Row>) -> Vec<String> {
    if folder == "research" {
        rows.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.name.cmp(&b.name)));
    } else {
        rows.sort_by(|a, b| a.year.cmp(&b.year).then_with(|| a.name.cmp(&b.name)));
    }
    let cols = columns(folder);
    let mut lines = vec![
        format!("| {} |", cols.join(" | ")),
        format!("| {} |", vec!["---"; cols.len()].join(" | ")),
    ];
    lines.extend(rows.iter().map(|r| format!("| {} |", r.cells.join(" | "))));
    lines
}

fn indexable<'a>(notes: &'a [Note], folder: &str) -> impl Iterator<Item = &'a Note> {
    let folder = folder.to_owned();
    notes
        .iter()
        .filter(move |n| n.kind == folder && n.error.is_none() && matches!(n.meta, Value::Map(_)))
}

fn domain_notes<'a>(notes: &'a [Note], folder: &str, domain: &str) -> Vec<&'a Note> {
    indexable(notes, folder)
        .filter(|n| parts(&n.rel).0 == domain)
        .collect()
}

/// Headings of a note in its domain README: each most-specific known topic under the domain, else `general`.
fn subtopics<'a>(note: &'a Note, domain: &str, topics: &Topics) -> Vec<&'a str> {
    let known: Vec<&str> = listed_topics(&note.meta)
        .into_iter()
        .filter(|t| topics.contains(t))
        .collect();
    let mut found: Vec<&str> = topics
        .leaves(&known)
        .into_iter()
        .filter(|t| *t != domain && topics.root_of(t) == domain)
        .collect();
    found.sort_unstable();
    if found.is_empty() {
        found.push("general");
    }
    found
}

fn domains(topics: &Topics) -> Vec<&str> {
    let mut found: Vec<&str> = topics.domains().collect();
    found.sort_unstable();
    found
}

fn render_index(folder: &str, notes: &[Note], topics: &Topics) -> Result<String, Stop> {
    if folder == "research" {
        let rows = indexable(notes, folder)
            .map(|n| row(n, topics))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(if rows.is_empty() {
            NO_ENTRIES.to_owned()
        } else {
            format!("\n{}\n", table(folder, rows).join("\n"))
        });
    }
    let mut lines = vec!["| Domain | Notes |".to_owned(), "| --- | --- |".to_owned()];
    for domain in domains(topics) {
        let count = domain_notes(notes, folder, domain).len();
        if count > 0 {
            lines.push(format!("| [{domain}]({domain}/README.md) | {count} |"));
        }
    }
    Ok(if lines.len() == 2 {
        NO_ENTRIES.to_owned()
    } else {
        format!("\n{}\n", lines.join("\n"))
    })
}

/// One table per subtopic, `general` last.
fn render_domain(
    folder: &str,
    domain: &str,
    notes: &[Note],
    topics: &Topics,
) -> Result<String, Stop> {
    let mut groups: Vec<(&str, Vec<Row>)> = Vec::new();
    for note in domain_notes(notes, folder, domain) {
        for heading in subtopics(note, domain, topics) {
            let entry = row(note, topics)?;
            match groups.iter_mut().find(|(name, _)| *name == heading) {
                Some((_, rows)) => rows.push(entry),
                None => groups.push((heading, vec![entry])),
            }
        }
    }
    if groups.is_empty() {
        return Ok(NO_ENTRIES.to_owned());
    }
    groups.sort_by(|a, b| (a.0 == "general", a.0).cmp(&(b.0 == "general", b.0)));
    let mut out: Vec<String> = Vec::new();
    for (name, rows) in groups {
        out.extend([String::new(), format!("### {name}"), String::new()]);
        out.extend(table(folder, rows));
    }
    Ok(format!("{}\n", out.join("\n")))
}

/// Replaces the block between the markers, or appends one when there are no markers at all.
fn with_index(text: &str, block: &str) -> Result<String, String> {
    let (starts, ends) = (
        text.matches(INDEX_START).count(),
        text.matches(INDEX_END).count(),
    );
    let (start, end) = (text.find(INDEX_START), text.find(INDEX_END));
    if (starts, ends) != (0, 0) {
        match (start, end) {
            (Some(s), Some(e)) if starts == 1 && ends == 1 && s < e => {
                return Ok(format!(
                    "{}{block}{}",
                    &text[..s + INDEX_START.len()],
                    &text[e..]
                ));
            }
            _ => return Err(BAD_MARKERS.to_owned()),
        }
    }
    let sep = if text.is_empty() || text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    Ok(format!("{text}{sep}{INDEX_START}{block}{INDEX_END}\n"))
}

struct Target {
    path: PathBuf,
    rel: String,
    block: String,
    /// The text of a README that is missing; `None`: do not create it.
    default: Option<String>,
}

fn purpose(folder: &str, domain: &str) -> String {
    match folder {
        "literature" => format!("Our readings of external sources about {domain}."),
        _ => format!("Reusable conclusions about {domain}."),
    }
}

/// A README as the store would have it once `overlay` is written: `None` when it is no file.
fn readme_text(path: &Path, rel: &str, overlay: Overlay) -> Option<Result<String, String>> {
    match overlay.iter().find(|(r, _)| r == rel) {
        Some((_, text)) => text.as_deref().map(|text| Ok(normalized(text))),
        None => files::is_file(path).then(|| read_text(path)),
    }
}

/// Whether the README is a file once `overlay` is written, without reading it.
fn readme_exists(path: &Path, rel: &str, overlay: Overlay) -> bool {
    match overlay.iter().find(|(r, _)| r == rel) {
        Some((_, text)) => text.is_some(),
        None => files::is_file(path),
    }
}

fn targets(
    root: &Path,
    notes: &[Note],
    topics: &Topics,
    overlay: Overlay,
) -> Result<Vec<Target>, Stop> {
    let mut found = Vec::new();
    let target = |rel: String, block: String, default: Option<String>| Target {
        path: root.join(&rel),
        rel,
        block,
        default,
    };
    for folder in FOLDERS {
        let block = render_index(folder, notes, topics)?;
        found.push(target(format!("{folder}/README.md"), block, None));
        if folder == "research" {
            continue;
        }
        for domain in domains(topics) {
            let rel = format!("{folder}/{domain}/README.md");
            let has_notes = !domain_notes(notes, folder, domain).is_empty();
            if !has_notes && !readme_exists(&root.join(&rel), &rel, overlay) {
                continue;
            }
            let block = render_domain(folder, domain, notes, topics)?;
            let mut capitalized = folder.to_owned();
            capitalized[..1].make_ascii_uppercase();
            let default = has_notes
                .then(|| format!("# {capitalized}: {domain}\n\n{}\n", purpose(folder, domain)));
            found.push(target(rel, block, default));
        }
    }
    Ok(found)
}

/// The README text with its block rewritten; `None` when nothing is to be written.
fn new_text(target: &Target, overlay: Overlay) -> Result<Option<String>, Stop> {
    let refused = |error: String| Stop::Message(format!("{}: {error}", target.rel));
    let Some(read) = readme_text(&target.path, &target.rel, overlay) else {
        return match &target.default {
            None => Ok(None),
            Some(default) => with_index(default, &target.block)
                .map(Some)
                .map_err(refused),
        };
    };
    let text = read.map_err(refused)?;
    let new = with_index(&text, &target.block).map_err(refused)?;
    Ok((new != text).then_some(new))
}

/// The 1-based line of the start marker, 1 when there is none (`_index_start_line`).
fn start_line(text: &str) -> usize {
    text.find(INDEX_START)
        .map_or(1, |start| text[..start].matches('\n').count() + 1)
}

/// Rule 9 of `mem check`: the problems of the READMEs whose generated block is missing or stale.
///
/// # Errors
/// [`Stop::Unsupported`] for the cases `apply_index` leaves to Python.
pub(super) fn stale_indexes(
    root: &Path,
    notes: &[Note],
    topics: &Topics,
) -> Result<Vec<Problem>, Stop> {
    let mut problems = Vec::new();
    for target in targets(root, notes, topics, &[])? {
        if !files::is_file(&target.path) {
            if target.default.is_some() {
                problems.push(Problem::new(
                    &target.rel,
                    1,
                    "missing readme: run mem index",
                ));
            }
            continue;
        }
        let text = match read_text(&target.path) {
            Ok(text) => text,
            Err(error) => {
                problems.push(Problem::new(
                    &target.rel,
                    1,
                    format!("unreadable index README ({error}): save it as UTF-8 text"),
                ));
                continue;
            }
        };
        match with_index(&text, &target.block) {
            Err(message) => problems.push(Problem::new(&target.rel, start_line(&text), message)),
            Ok(new) if new != text => problems.push(Problem::new(
                &target.rel,
                start_line(&text),
                "index stale: run mem index",
            )),
            Ok(_) => {}
        }
    }
    Ok(problems)
}

/// A name Python reads as lone surrogates cannot be written by its `encode("utf-8")`: the caller hands such a store over.
fn has_stand_in(rel: &str) -> bool {
    files::code_points(rel).any(|c| (0xdc80..=0xdcff).contains(&c))
}

/// Every README that must change, rendered; the first refusal stops the whole.
fn pending(root: &Path, overlay: Overlay) -> Result<Vec<(Target, String)>, Stop> {
    changed(judged_targets(root, overlay)?, overlay)
}

/// The READMEs a render looks at, from one reading of the notes.
fn judged_targets(root: &Path, overlay: Overlay) -> Result<Vec<Target>, Stop> {
    let topics = Topics::load(root)?;
    let notes = discover_notes_over(root, overlay);
    if notes.iter().any(|n| has_stand_in(&n.rel)) {
        return Err(Stop::Unsupported);
    }
    targets(root, &notes, &topics, overlay)
}

/// Those of `targets` whose text changes, with the new one.
fn changed(targets: Vec<Target>, overlay: Overlay) -> Result<Vec<(Target, String)>, Stop> {
    let mut pending = Vec::new();
    for target in targets {
        if let Some(new) = new_text(&target, overlay)? {
            pending.push((target, new));
        }
    }
    Ok(pending)
}

/// The paths of every README that carries a generated block (`index_targets`), existing or not.
///
/// # Errors
/// As [`apply_index`] up to its first write.
pub(super) fn listing_paths(root: &Path) -> Result<Vec<PathBuf>, Stop> {
    let topics = Topics::load(root)?;
    let notes = discover_notes(root);
    Ok(targets(root, &notes, &topics, &[])?
        .into_iter()
        .map(|target| target.path)
        .collect())
}

/// [`check_index`] and [`listing_paths`] from one reading of the notes: the paths, none when the topics or the
/// targets are refused with a message, and [`Stop::Unsupported`] for an index this port does not judge.
pub(super) fn judged_listing_paths(root: &Path) -> Result<Vec<PathBuf>, Stop> {
    let targets = match judged_targets(root, &[]) {
        Ok(targets) => targets,
        Err(Stop::Message(_)) => return Ok(Vec::new()),
        Err(Stop::Unsupported) => return Err(Stop::Unsupported),
    };
    let paths = targets.iter().map(|target| target.path.clone()).collect();
    match changed(targets, &[]) {
        Err(Stop::Unsupported) => Err(Stop::Unsupported),
        Ok(_) | Err(Stop::Message(_)) => Ok(paths),
    }
}

/// Renders every index block without writing: what [`apply_index`] would answer before its first write.
///
/// # Errors
/// As [`apply_index`] up to its first write.
pub fn check_index(root: &Path) -> Result<(), Stop> {
    pending(root, &[]).map(drop)
}

/// [`check_index`] on the store as it would be once `overlay` is written (a file's new text, or `None` for a file
/// that is gone): the verdict of the rebuild that follows a group undo, before its first write.
///
/// # Errors
/// As [`apply_index`] up to its first write.
pub fn check_index_after(root: &Path, overlay: &[(String, Option<String>)]) -> Result<(), Stop> {
    pending(root, overlay).map(drop)
}

/// The index blocks, rendered and accepted, not yet written.
pub struct Rendered(Vec<(Target, String)>);

impl Rendered {
    /// The READMEs [`Rendered::write`] writes.
    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(|(target, _)| target.path.as_path())
    }

    /// Writes every README; the first failure is the text of Python's `OSError`.
    ///
    /// # Errors
    /// The message of the failed write.
    pub fn write(self) -> Result<Vec<String>, String> {
        let write = |path: &Path, step: std::io::Result<()>| {
            step.map_err(|e| files::io_error(path, &e).message)
        };
        for (target, new) in &self.0 {
            if let Some(parent) = target.path.parent() {
                write(parent, std::fs::create_dir_all(parent))?;
            }
            write(
                &target.path,
                safe_io::replace_file(&target.path, new.as_bytes(), None),
            )?;
        }
        Ok(self.0.into_iter().map(|(target, _)| target.rel).collect())
    }
}

/// Renders every index block without writing: the part of Python's `apply_index` that raises `FrontmatterError`.
///
/// # Errors
/// As [`apply_index`] up to its first write.
pub fn render_pending(root: &Path) -> Result<Rendered, Stop> {
    pending(root, &[]).map(Rendered)
}

/// Rewrites every index block and returns the store-relative paths that changed.
///
/// # Errors
/// [`Stop::Message`] with Python's text (a refused README, a failed write); [`Stop::Unsupported`] for a case left to
/// Python: topics it words itself, a name that is not UTF-8, an integer year beyond 128 bits.
pub fn apply_index(root: &Path) -> Result<Vec<String>, Stop> {
    render_pending(root)?.write().map_err(Stop::Message)
}

#[cfg(test)]
mod tests;
