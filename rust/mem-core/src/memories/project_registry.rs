//! `mem projects list`, `add` and `remove` (`commands/projects.py`: `_projects_list`, `_projects_add`,
//! `_projects_remove`): the machine's registry of projects.
//!
//! Every decision comes before the first write; the registry file is replaced whole, as Python does (no lock:
//! Python takes none).

use super::locations::register::{self, Edit};
use super::locations::{Link, Locations, Refusal, git_remotes};
use super::{Outcome, Scope, load_memories};
use crate::config::{Env, data_dir, expand_user};
use crate::files::{self, io_error, resolve};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub(super) const NO_DATA: &str =
    "mem: no data folder is set (MEM_DATA, XDG_STATE_HOME or HOME), so there is no registry.\n";

pub(super) fn failed(stderr: String) -> Outcome {
    Outcome::Done {
        stdout: String::new(),
        stderr,
        code: 2,
    }
}

pub(super) fn done(stdout: String) -> Outcome {
    Outcome::Done {
        stdout,
        stderr: String::new(),
        code: 0,
    }
}

/// The refusal of a registry this build cannot write back.
fn unwritable(env: &Env, why: &str) -> Outcome {
    let file = register::registry_file(env).unwrap_or_else(|| PathBuf::from("projects.json"));
    failed(format!(
        "mem: the registry of projects {} cannot be written ({why}); nothing was written.\n",
        file.display()
    ))
}

/// A location that cannot be resolved.
pub(super) fn unresolved(why: &Refusal) -> Outcome {
    let why = match why {
        Refusal::Python(why) | Refusal::Unreachable(Some(why)) => why.clone(),
        other => format!("{other:?}"),
    };
    failed(format!("mem: {why}\n"))
}

/// A data folder that exists but is no folder.
fn data_in_the_way(env: &Env) -> bool {
    data_dir(env).is_some_and(|data| data.exists() && !files::is_dir(&data))
}

/// A registry that cannot be used is a refusal that names the file (Python's wording says only what is wrong with it).
pub(super) fn unusable_registry(env: &Env) -> Outcome {
    // the callers have checked the data folder, so the file is always named; the plain name is only a fallback
    let file = register::registry_file(env).unwrap_or_else(|| PathBuf::from("projects.json"));
    failed(format!(
        "mem: the registry of projects {} cannot be used: it must be readable JSON holding a mapping of projects, each with a text \"path\". Repair or delete the file.\n",
        file.display()
    ))
}

/// Writes what an edit planned; a failure is Python's `mem: <error>` with exit 2.
fn apply(env: &Env, planned: &register::Planned) -> Result<(), Outcome> {
    register::write(planned).map_err(|e| {
        let at = register::registry_file(env).unwrap_or_default();
        failed(format!("mem: {}\n", io_error(&at, &e).message))
    })
}

/// `mem projects add PATH [--name NAME]`.
#[must_use]
pub fn projects_add(env: &Env, path: &str, name: Option<&str>, today: &str) -> Outcome {
    if data_dir(env).is_none() {
        return failed(NO_DATA.to_owned());
    }
    // `Path("")` is the working folder
    let path = if path.is_empty() { "." } else { path };
    let Ok(expanded) = expand_user(path, env) else {
        return failed(format!("mem: {path}: the home folder is not known.\n"));
    };
    let resolved = resolve(&expanded);
    let Some(text) = resolved.to_str() else {
        return failed(format!(
            "mem: {} is not a UTF-8 path; nothing was written.\n",
            resolved.display()
        ));
    };
    if !files::is_dir(&resolved) {
        return failed(format!("mem: {text} is not a folder.\n"));
    }
    if data_in_the_way(env) {
        return unwritable(env, "the data folder is not a folder");
    }
    match register::add(env, text, today, name) {
        Err(why) => unwritable(env, &why.0),
        Ok(Edit::Taken { name, path }) => {
            failed(format!("mem: the name {name} is taken by {path}\n"))
        }
        Ok(Edit::Unusable | Edit::Unknown) => unusable_registry(env),
        Ok(Edit::Write { name, planned }) => match apply(env, &planned) {
            Ok(()) => done(format!("{name}\t{text}\n")),
            Err(outcome) => outcome,
        },
    }
}

/// `mem projects remove NAME`.
#[must_use]
pub fn projects_remove(env: &Env, name: &str) -> Outcome {
    if data_dir(env).is_none() {
        return failed(NO_DATA.to_owned());
    }
    match register::remove(env, name) {
        Err(why) => unwritable(env, &why.0),
        Ok(Edit::Unknown) => failed(format!(
            "mem: no project named {name} (see mem projects list)\n"
        )),
        Ok(Edit::Write { planned, .. }) => match apply(env, &planned) {
            Ok(()) => done(String::new()),
            Err(outcome) => outcome,
        },
        Ok(Edit::Unusable | Edit::Taken { .. }) => unusable_registry(env),
    }
}

/// What `mem projects list` reads: the environment, the clock, and the store `--root` names.
pub struct ProjectsListCall<'a> {
    pub env: &'a Env,
    pub sandboxed: bool,
    pub store: Option<&'a Path>,
    pub today: &'a str,
}

/// `str(Path(raw))`.
pub(super) fn printed(raw: &str) -> String {
    let rebuilt: PathBuf = Path::new(raw).components().collect();
    if rebuilt.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        rebuilt.display().to_string()
    }
}

fn status(
    call: &ProjectsListCall<'_>,
    places: &Locations<'_>,
    path: &Path,
) -> Result<String, Outcome> {
    let folder = match places.memory_folder(path) {
        Ok(folder) => folder,
        // `LinkUnreachableError` is the row's status, not a stop
        Err(Refusal::Unreachable(_)) => return Ok("unreachable".to_owned()),
        Err(why) => return Err(unresolved(&why)),
    };
    let live = load_memories(&folder, Scope::Project)
        .iter()
        .filter(|m| m.is_live(call.today))
        .count();
    Ok(if live == 1 {
        "1 memory".to_owned()
    } else {
        format!("{live} memories")
    })
}

/// `_entry_link`: the link a registered project belongs to: its registry flag, else its remotes against the store's
/// links, a live one first.
fn entry_link<'l>(
    env: &Env,
    places: &Locations<'_>,
    path: &Path,
    links: &'l [Link],
) -> Option<&'l Link> {
    if let Some(slug) = places.flagged_slug(path) {
        return links.iter().find(|link| link.slug == slug);
    }
    if links.is_empty() || !files::is_dir(path) {
        return None;
    }
    let remotes = git_remotes(path, env).ok().flatten().unwrap_or_default();
    [true, false].into_iter().find_map(|live_only| {
        remotes.iter().find_map(|remote| {
            links
                .iter()
                .filter(|link| !(live_only && link.unlinked))
                .find(|link| link.remotes.contains(remote))
        })
    })
}

/// `_link_cells`.
fn link_cells(link: &Link, named: bool) -> String {
    let mut state = if link.unlinked {
        format!("unlinked {}", link.since)
    } else {
        format!("linked {}", link.slug)
    };
    if named && link.unlinked {
        state.push(' ');
        state.push_str(&link.slug);
    }
    format!("\t{state}\t{}", link.remotes.join(","))
}

/// `project_move.leftovers`: the files the project's `.memory/` still holds; links and temporary files do not count.
fn leftovers(folder: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => leftovers(&entry.path()),
            Ok(kind) if kind.is_file() => usize::from(
                !entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".mem-move.tmp"),
            ),
            _ => 0,
        })
        .sum()
}

/// `_print_clashes`: a remote two live links claim.
fn clashes(links: &[Link]) -> String {
    let mut claims: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for link in links.iter().filter(|link| !link.unlinked) {
        for remote in &link.remotes {
            claims.entry(remote).or_default().push(&link.slug);
        }
    }
    let mut out = String::new();
    for (remote, slugs) in claims.into_iter().filter(|(_, slugs)| slugs.len() > 1) {
        let _ = writeln!(out, "clash\t{remote}\t{}", slugs.join(","));
    }
    out
}

/// `mem projects list`.
#[must_use]
pub fn projects_list(call: &ProjectsListCall<'_>) -> Outcome {
    match list(call) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn list(call: &ProjectsListCall<'_>) -> Result<Outcome, Outcome> {
    if data_dir(call.env).is_none() {
        return Ok(failed(NO_DATA.to_owned()));
    }
    let linked_store =
        Locations::with_store(call.env, call.sandboxed, call.store.map(Path::to_owned));
    let links = linked_store
        .links()
        .map_err(|why| unresolved(&why))?
        .unwrap_or_default();
    let places = Locations::new(call.env, call.sandboxed).map_err(|why| unresolved(&why))?;
    let mut entries = places
        .registry()
        .map_err(|_| unusable_registry(call.env))?
        .to_vec();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = String::new();
    let mut shown = Vec::new();
    for entry in &entries {
        let raw = printed(&entry.path.to_string_lossy());
        let link = entry_link(call.env, &places, &entry.path, links);
        shown.extend(link.map(|link| link.slug.as_str()));
        let folder = files::is_dir(&entry.path);
        let cells = if folder {
            status(call, &places, &entry.path)?
        } else {
            "missing".to_owned()
        };
        let _ = write!(out, "{}\t{cells}\t{raw}", entry.name);
        if let Some(link) = link {
            out.push_str(&link_cells(link, true));
            let left = if folder && !link.unlinked {
                leftovers(&entry.path.join(super::PROJECT_DIR))
            } else {
                0
            };
            if left > 0 {
                let _ = write!(out, "\tleftovers: {left} files in .memory/");
            }
        }
        out.push('\n');
    }
    for link in links.iter().filter(|l| !shown.contains(&l.slug.as_str())) {
        let _ = writeln!(
            out,
            "{}\tno folder on this machine\t-{}",
            link.slug,
            link_cells(link, false)
        );
    }
    out.push_str(&clashes(links));
    Ok(done(out))
}

#[cfg(test)]
mod tests {
    use super::{ProjectsListCall, projects_add, projects_list, projects_remove};
    use crate::config::Env;
    use crate::memories::Outcome;

    fn env(data: Option<&std::path::Path>) -> Env {
        let data = data.map(|folder| folder.to_string_lossy().into_owned());
        let mut pairs = vec![("MEM_TEST_CLOCK", "1")];
        if let Some(data) = data.as_deref() {
            pairs.push(("MEM_DATA", data));
        }
        Env::from_pairs(pairs)
    }

    fn done(outcome: Outcome) -> (String, String, i32) {
        match outcome {
            Outcome::Done {
                stdout,
                stderr,
                code,
            } => (stdout, stderr, code),
            Outcome::Defer(why) => panic!("handed over: {why:?}"),
        }
    }

    #[test]
    fn without_a_data_folder_every_verb_says_so() {
        let none = env(None);
        let said = "mem: no data folder is set (MEM_DATA, XDG_STATE_HOME or HOME), so there is no registry.\n";
        let call = ProjectsListCall {
            env: &none,
            sandboxed: false,
            store: None,
            today: "2026-12-01",
        };
        for outcome in [
            projects_list(&call),
            projects_add(&none, "x", None, "2026-12-01"),
            projects_remove(&none, "x"),
        ] {
            assert_eq!(done(outcome), (String::new(), said.to_owned(), 2));
        }
    }

    #[test]
    fn add_then_remove_round_trips_the_registry_bytes() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let project = root.path().join("app");
        std::fs::create_dir_all(&project).unwrap();
        let env = env(Some(&data));
        let path = project.to_str().unwrap();
        let (out, _, code) = done(projects_add(&env, path, None, "2026-12-01"));
        assert_eq!((code, out.starts_with("app\t")), (0, true));
        let written = std::fs::read_to_string(data.join("projects.json")).unwrap();
        assert!(
            written.starts_with("{\n  \"app\": {\n    \"path\": "),
            "{written}"
        );
        assert!(
            written.ends_with("\"seen\": \"2026-12-01\"\n  }\n}\n"),
            "{written}"
        );
        assert_eq!(done(projects_remove(&env, "app")).2, 0);
        assert_eq!(
            std::fs::read_to_string(data.join("projects.json")).unwrap(),
            "{}\n"
        );
    }
}
