//! `mem projects list`, `add` and `remove` (`commands/projects.py`: `_projects_list`, `_projects_add`,
//! `_projects_remove`): the machine's registry of projects.
//!
//! Native where nothing is linked: a store with a link (any `projects/*/mem-project.yaml`) adds link, remote and
//! leftover cells this port does not word, so `list` hands over there. Every decision comes before the first write;
//! the registry file is replaced whole, as Python does (no lock: Python takes none).

use super::locations::register::{self, Edit};
use super::locations::{Locations, Refusal};
use super::{Outcome, Scope, Unsupported, load_memories};
use crate::config::{Env, data_dir, expand_user};
use crate::files::{self, io_error, resolve};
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

fn unsupported(why: &Unsupported) -> Outcome {
    Outcome::deferred(&why.0)
}

/// A data folder that exists but is no folder: Python's `mkdir` and `write_text` fail with errors this port does not
/// word.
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
    if path.is_empty() {
        return Outcome::unported("an empty project path");
    }
    let Ok(expanded) = expand_user(path, env) else {
        return Outcome::unported("a ~user or homeless project path");
    };
    let resolved = resolve(&expanded);
    let Some(text) = resolved.to_str() else {
        return Outcome::unported("a project path that is not text");
    };
    if !files::is_dir(&resolved) {
        return failed(format!("mem: {text} is not a folder.\n"));
    }
    if data_in_the_way(env) {
        return Outcome::unported("a data folder that is no folder");
    }
    match register::add(env, text, today, name) {
        Err(why) => unsupported(&why),
        Ok(Edit::Taken { name, path }) => {
            failed(format!("mem: the name {name} is taken by {path}\n"))
        }
        Ok(Edit::Unusable) => unusable_registry(env),
        Ok(Edit::Unknown) => Outcome::unported("an edit that names nothing"),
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
        Err(why) => unsupported(&why),
        Ok(Edit::Unknown) => failed(format!(
            "mem: no project named {name} (see mem projects list)\n"
        )),
        Ok(Edit::Write { planned, .. }) => match apply(env, &planned) {
            Ok(()) => done(String::new()),
            Err(outcome) => outcome,
        },
        Ok(Edit::Unusable) => unusable_registry(env),
        Ok(Edit::Taken { .. }) => Outcome::unported("an edit that names nothing"),
    }
}

/// What `mem projects list` reads: the environment, the clock, and the store `--root` names.
pub struct ProjectsListCall<'a> {
    pub env: &'a Env,
    pub sandboxed: bool,
    pub store: Option<&'a Path>,
    pub today: &'a str,
}

/// `str(Path(raw))` when it is `raw` itself: a path `pathlib` would print differently (a `.` part, a doubled or
/// trailing separator) is not worded here.
pub(super) fn printed(raw: &str) -> Option<&str> {
    let rebuilt: PathBuf = Path::new(raw).components().collect();
    (rebuilt.to_str() == Some(raw) && !raw.is_empty()).then_some(raw)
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
        Err(why) => return Err(Outcome::deferred(&format!("{why:?}"))),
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
    if linked_store
        .has_links()
        .map_err(|why: Refusal| Outcome::deferred(&format!("{why:?}")))?
    {
        return Err(Outcome::unported("a store with linked projects"));
    }
    let places = Locations::new(call.env, call.sandboxed)
        .map_err(|why| Outcome::deferred(&format!("{why:?}")))?;
    let mut entries = places
        .registry()
        .map_err(|_| unusable_registry(call.env))?
        .to_vec();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = String::new();
    for entry in &entries {
        let raw = entry.path.to_str().and_then(printed).ok_or_else(|| {
            Outcome::unported("a registered path pathlib would print differently")
        })?;
        let cells = if files::is_dir(&entry.path) {
            status(call, &places, &entry.path)?
        } else {
            "missing".to_owned()
        };
        let _ = writeln!(out, "{}\t{cells}\t{raw}", entry.name);
    }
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
