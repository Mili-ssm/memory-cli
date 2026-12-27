//! Where files and folders may be and how they are named: rules 1 (names), 7 (flat) and 8 (domain) of
//! `notes/check.py`.

use super::unread;
use super::{Context, Problem, key_line};
use crate::files;
use crate::notes::Stop;
use crate::notes::meta::get;
use crate::yaml::Value;
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use super::fields::instruction_word;

const MAX_KNOWLEDGE_NAME: usize = 80;
/// Folders `.gitignore` keeps out of git, which `_has_committable_file` skips (`store_limits.LOCAL_DIRS`).
pub(super) const LOCAL_DIRS: [&str; 7] = [
    "__pycache__",
    ".venv",
    "target",
    "node_modules",
    ".pytest_cache",
    ".sources",
    ".playwright-mcp",
];

static LITERATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[0-9]{4}-[a-z0-9]+-[a-z0-9]+(-[a-z0-9]+)*\.md\z").expect("a valid pattern")
});
static KNOWLEDGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[a-z][a-z0-9]*(-[a-z0-9]+)*\.md\z").expect("a valid pattern"));
static RESEARCH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[0-9]{4}-(0[1-9]|1[0-2])-[a-z0-9]+(-[a-z0-9]+)*\z").expect("a valid pattern")
});

/// `NAME_PATTERNS["research"].fullmatch(name)`.
pub(super) fn research_name(name: &str) -> bool {
    RESEARCH.is_match(name)
}

/// `NAME_PATTERNS["literature"].fullmatch(name)`.
pub(in crate::notes) fn literature_name(name: &str) -> bool {
    LITERATURE.is_match(name)
}

/// A folder entry: its name and path.
pub(super) struct Entry {
    pub name: String,
    pub path: PathBuf,
}

/// The entries of `dir` that are not hidden, or none when it is not a folder (`_visible`).
///
/// # Errors
/// [`Stop::Message`] when the folder cannot be listed.
pub(super) fn visible(dir: &Path) -> Result<Vec<Entry>, Stop> {
    if !files::is_dir(dir) {
        return Ok(Vec::new());
    }
    let entries = std::fs::read_dir(dir).map_err(|error| unread(dir, &error))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unread(dir, &error))?;
        let name = files::name_text(&entry.file_name())
            .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
        if !name.starts_with('.') {
            found.push(Entry {
                name,
                path: entry.path(),
            });
        }
    }
    Ok(found)
}

/// `Path.suffix == ".md"` of a name that is not hidden.
pub(super) fn is_markdown(name: &str) -> bool {
    name.as_bytes().ends_with(b".md") && name.len() > 3
}

fn join(parts: &[&str]) -> String {
    parts.join("/")
}

/// `NAME_PATTERNS["knowledge"].fullmatch(name)` (the name with its `.md`).
pub(in crate::notes) fn is_knowledge_name(name: &str) -> bool {
    KNOWLEDGE.is_match(name)
}

/// `_knowledge_name_problem`: why a stem that fits the pattern still reads wrong, if it does.
pub(in crate::notes) fn knowledge_name_problem(stem: &str) -> Option<String> {
    if let Some(word) = instruction_word(stem) {
        return Some(format!(
            "knowledge name reads as an instruction (\"{word}-...\"): rename to a declarative claim such as \"x-is-y\" and update links"
        ));
    }
    let length = stem.chars().count();
    (length > MAX_KNOWLEDGE_NAME).then(|| {
        format!(
            "knowledge name too long ({length} characters): shorten the filename to at most {MAX_KNOWLEDGE_NAME} characters (keep the full sentence in `claim`) and update links"
        )
    })
}

/// `_NAME_FIX[kind]` of a literature or knowledge note.
pub(in crate::notes) fn name_fix(kind: &str) -> &'static str {
    if kind == "literature" {
        "rename to year-firstauthor-slug.md"
    } else {
        "rename to lowercase-words-with-hyphens.md, starting with a letter"
    }
}

fn name_message(kind: &str, name: &str) -> Option<String> {
    let pattern = if kind == "literature" {
        &LITERATURE
    } else {
        &KNOWLEDGE
    };
    if !pattern.is_match(name) {
        return Some(format!("invalid name: {}", name_fix(kind)));
    }
    if kind != "knowledge" {
        return None;
    }
    knowledge_name_problem(&name[..name.len() - 3])
}

/// Whether git would store anything from an investigation folder (`_has_committable_file`): any file outside
/// `data/` and the folders `.gitignore` names. A folder link is not followed.
fn has_committable_file(folder: &Path, top: bool) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    let mut folders = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        if files::is_dir(&entry.path()) {
            let name = files::name_text(&entry.file_name()).unwrap_or_default();
            let local = LOCAL_DIRS.contains(&name.as_str()) || (top && name == "data");
            if !local && !files::is_link(&entry.path()) {
                folders.push(entry.path());
            }
        } else {
            return true;
        }
    }
    folders.iter().any(|f| has_committable_file(f, false))
}

fn research_folder(entry: &Entry, out: &mut Vec<Problem>) {
    let path = format!("research/{}", entry.name);
    if !RESEARCH.is_match(&entry.name) {
        out.push(Problem::new(
            &path,
            1,
            "invalid name: rename the folder to YYYY-MM-slug",
        ));
    }
    if !files::is_file(&entry.path.join("README.md")) && has_committable_file(&entry.path, true) {
        out.push(Problem::new(
            &path,
            1,
            format!(
                "missing readme: create {path}/README.md by copying templates/research.md and filling it"
            ),
        ));
    }
}

/// Rule 1: filenames and research folder names; `research/` holds only `README.md` and `<id>/`.
pub(super) fn names(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let root = context.root;
    for kind in ["literature", "knowledge"] {
        for domain in visible(&root.join(kind))? {
            if !files::is_dir(&domain.path) {
                continue;
            }
            for note in visible(&domain.path)? {
                if files::is_file(&note.path)
                    && is_markdown(&note.name)
                    && note.name != "README.md"
                    && let Some(message) = name_message(kind, &note.name)
                {
                    out.push(Problem::new(
                        join(&[kind, &domain.name, &note.name]),
                        1,
                        message,
                    ));
                }
            }
        }
    }
    for entry in visible(&root.join("research"))? {
        if files::is_dir(&entry.path) {
            research_folder(&entry, out);
        } else if entry.name != "README.md" {
            out.push(Problem::new(
                join(&["research", &entry.name]),
                1,
                "not allowed here: research/ holds only README.md and <id>/ folders; move the file into a research folder",
            ));
        }
    }
    Ok(())
}

fn flat_folder(
    kind: &str,
    folder: &Entry,
    domains: Option<&[&str]>,
    out: &mut Vec<Problem>,
) -> Result<(), Stop> {
    let path = join(&[kind, &folder.name]);
    if domains.is_some_and(|d| !d.contains(&folder.name.as_str())) {
        out.push(Problem::new(
            &path,
            1,
            format!(
                "not allowed here: {kind}/ holds only README.md and folders named after root topics of topics.yaml; rename or remove it"
            ),
        ));
    }
    for inner in visible(&folder.path)? {
        if files::is_dir(&inner.path) || !is_markdown(&inner.name) {
            out.push(Problem::new(
                format!("{path}/{}", inner.name),
                1,
                format!(
                    "not allowed here: {kind}/{}/ holds only .md notes; move or remove it",
                    folder.name
                ),
            ));
        }
    }
    Ok(())
}

/// Rule 7: `literature/` and `knowledge/` hold `README.md` and domain folders, which hold only `.md` files.
pub(super) fn flat(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let domains: Option<Vec<&str>> = context.topics.map(|t| t.domains().collect());
    for kind in ["literature", "knowledge"] {
        for entry in visible(&context.root.join(kind))? {
            if files::is_dir(&entry.path) {
                flat_folder(kind, &entry, domains.as_deref(), out)?;
            } else if entry.name != "README.md" {
                out.push(Problem::new(
                    join(&[kind, &entry.name]),
                    1,
                    format!(
                        "not allowed here: {kind}/ holds only README.md and domain folders; move the file into {kind}/<domain>/"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Rule 8: a literature or knowledge note lives under the root of at least one of its topics.
pub(super) fn domain(context: &Context, out: &mut Vec<Problem>) {
    let Some(topics) = context.topics else {
        return;
    };
    let domains: Vec<&str> = topics.domains().collect();
    for note in context.notes {
        let Some(Value::List(listed)) = get(&note.meta, "topics") else {
            continue;
        };
        if note.kind == "research" {
            continue;
        }
        let mut roots: Vec<&str> = Vec::new();
        for topic in listed {
            if let Value::Str(id) = topic
                && topics.contains(id)
            {
                let root = topics.root_of(id);
                if domains.contains(&root) && !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        let own = note.rel.split('/').nth(1).unwrap_or_default();
        if !roots.is_empty() && !roots.contains(&own) {
            let fix = roots
                .iter()
                .map(|r| format!("{}/{r}/", note.kind))
                .collect::<Vec<_>>()
                .join(" or ");
            out.push(Problem::new(
                &note.rel,
                key_line(&note.text, "topics"),
                format!("wrong domain: move to {fix}"),
            ));
        }
    }
}
