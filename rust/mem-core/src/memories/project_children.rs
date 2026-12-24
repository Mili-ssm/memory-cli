//! `mem projects children` (`commands/projects.py`: `_projects_children`, `_child_row`; `memories/children.py`):
//! the registered projects inside the current project that have memories, with their stage counts, link and the
//! date of their newest file.
//!
//! Read-only, apart from the registry writes of resolving a link.

use super::lifetimes::{layers, merged};
use super::locations::{Locations, Refusal};
use super::project_registry::{NO_DATA, done, failed, unresolved};
use super::search::{Stage, stage};
use super::{Memory, Outcome, Scope, live_file_count, load_memories};
use crate::config::{Env, data_dir};
use crate::files::{is_dir, resolve};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What the command reads: the environment, the clock, the working folder and the store `--root` names (a folder).
pub struct ProjectsChildrenCall<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no project is linked and none has children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
}

const STAGES: [&str; 3] = ["live", "cold", "forgotten"];

/// A child project: where its memories are, or why they cannot be reached.
struct Child {
    name: String,
    path: PathBuf,
    /// The slug of its link; `None` for a local `.memory/`.
    slug: Option<String>,
    memories: Result<PathBuf, String>,
}

/// `_child`: `None` for a project with no memory folder.
fn child(places: &Locations<'_>, name: &str, path: &Path) -> Result<Option<Child>, Outcome> {
    let make = |slug: Option<String>, memories: Result<PathBuf, String>| Child {
        name: name.to_owned(),
        path: path.to_owned(),
        slug,
        memories,
    };
    match places.linked(path) {
        Ok(Some(link)) => {
            let folder = link.folder;
            if is_dir(&folder) {
                return Ok(Some(make(Some(link.slug), Ok(folder))));
            }
            let why = format!("the linked folder {} is missing", folder.display());
            Ok(Some(make(Some(link.slug), Err(why))))
        }
        Ok(None) => {
            let folder = path.join(super::PROJECT_DIR);
            Ok(is_dir(&folder).then(|| make(None, Ok(folder))))
        }
        Err(Refusal::Unreachable(Some(problem))) => {
            Ok(Some(make(places.flagged_slug(path), Err(problem))))
        }
        Err(why) => Err(unresolved(&why)),
    }
}

/// `find_children`: the registered projects strictly inside `project` that have a memory folder, by path.
fn find_children(places: &Locations<'_>, project: &Path) -> Result<Vec<Child>, Outcome> {
    // a registry that cannot be read holds no children (Python's `find_children` swallows the `ValueError`)
    let registry = places.registry().unwrap_or_default();
    let mut found = Vec::new();
    for entry in registry {
        if !entry.path.starts_with(project) || entry.path == project || !is_dir(&entry.path) {
            continue;
        }
        found.extend(child(places, &entry.name, &entry.path)?);
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    if cfg!(windows) {
        // `WindowsPath` compares without case
        found.sort_by_key(|child| child.path.to_string_lossy().to_lowercase());
    }
    Ok(found)
}

/// `Child.relative`: the path below the project, `/`-separated.
fn relative(project: &Path, path: &Path) -> String {
    let below = path.strip_prefix(project).unwrap_or(path);
    let parts: Vec<_> = below
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

/// The `forget_after` in force for a project memory folder (`lifetimes_for(..., quiet=True, folder=...)`): a
/// settings layer that cannot be read is left out.
fn forget_after(call: &ProjectsChildrenCall<'_>, folder: &Path) -> Option<i64> {
    let layers: Vec<_> = layers(call.env, call.store, Some(folder), Scope::Project).collect();
    merged(&layers)
        .iter()
        .find(|row| row.key == "forget_after")
        .and_then(|row| row.days)
}

/// The UTC date of a modification time (`datetime.fromtimestamp(st_mtime, UTC).date()`); `None` past year 9999.
fn modified_day(newest: SystemTime) -> Option<String> {
    let stamp = jiff::Timestamp::try_from(newest).ok()?;
    let day = stamp.to_zoned(jiff::tz::TimeZone::UTC).date();
    Some(day.strftime("%Y-%m-%d").to_string())
}

/// The newest modification time of the memory files.
fn newest(memories: &[Memory]) -> Option<SystemTime> {
    memories
        .iter()
        .filter_map(|memory| {
            std::fs::metadata(memory.path.as_deref()?)
                .ok()?
                .modified()
                .ok()
        })
        .max()
}

fn stage_cell(counts: &[usize; 3]) -> String {
    STAGES
        .iter()
        .zip(counts)
        .map(|(stage, n)| format!("{stage} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `memories_label`.
fn memories_label(count: usize) -> String {
    if count == 1 {
        "1 memory".to_owned()
    } else {
        format!("{count} memories")
    }
}

/// `_child_row`: the tab-separated cells of one child and its stage counts.
fn row(call: &ProjectsChildrenCall<'_>, project: &Path, child: &Child) -> (String, [usize; 3]) {
    let link = child
        .slug
        .as_ref()
        .map_or_else(|| "local".to_owned(), |slug| format!("linked {slug}"));
    let head = format!("{}\t{}", child.name, relative(project, &child.path));
    let folder = match &child.memories {
        Ok(folder) => folder,
        Err(problem) => return (format!("{head}\tunreachable: {problem}\t{link}\t-"), [0; 3]),
    };
    let memories = load_memories(folder, Scope::Project);
    let limit = forget_after(call, folder);
    let mut counts = [0; 3];
    for memory in &memories {
        match stage(memory, call.today, limit) {
            Some(Stage::Live) => counts[0] += 1,
            Some(Stage::Cold) => counts[1] += 1,
            Some(Stage::Forgotten) => counts[2] += 1,
            None => {}
        }
    }
    let modified = newest(&memories)
        .and_then(modified_day)
        .map_or_else(|| "modified -".to_owned(), |day| format!("modified {day}"));
    (
        format!("{head}\t{}\t{link}\t{modified}", stage_cell(&counts)),
        counts,
    )
}

/// `mem projects children`.
#[must_use]
pub fn projects_children(call: &ProjectsChildrenCall<'_>) -> Outcome {
    match children(call) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn children(call: &ProjectsChildrenCall<'_>) -> Result<Outcome, Outcome> {
    if data_dir(call.env).is_none() {
        return Ok(failed(NO_DATA.to_owned()));
    }
    let places = Locations::new(call.env, call.sandboxed).map_err(|why| unresolved(&why))?;
    let root = places
        .project_root(call.cwd, None)
        .map_err(|why| unresolved(&why))?;
    let Some(root) = root else {
        return Ok(failed(
            "mem: not inside a project: no git repository here and MEM_PROJECT is not set.\n"
                .to_owned(),
        ));
    };
    let project = resolve(&root);
    let found = if call.sandboxed {
        Vec::new()
    } else {
        find_children(&places, &project)?
    };
    if found.is_empty() {
        return Ok(done("no child projects\n".to_owned()));
    }
    let mut out = String::new();
    let mut totals = [0; 3];
    for child in &found {
        let (line, counts) = row(call, &project, child);
        out.push_str(&line);
        out.push('\n');
        for (total, n) in totals.iter_mut().zip(counts) {
            *total += n;
        }
    }
    let memories: usize = found
        .iter()
        .filter_map(|child| child.memories.as_ref().ok())
        .map(|folder| live_file_count(folder))
        .sum();
    let n = found.len();
    let noun = if n == 1 { "child" } else { "children" };
    let _ = writeln!(
        out,
        "total\t{n} {noun}\t{} ({})",
        memories_label(memories),
        stage_cell(&totals)
    );
    Ok(done(out))
}

#[cfg(all(test, unix))]
mod tests {
    use super::{ProjectsChildrenCall, projects_children};
    use crate::config::Env;
    use crate::memories::Outcome;

    const MEMORY: &str =
        "---\nkind: lesson\nclaim: x\ncreated: '2026-11-01'\nobserved: 1\nstatus: active\n";

    fn said(outcome: Outcome) -> String {
        match outcome {
            Outcome::Done { stdout, code, .. } => {
                assert_eq!(code, 0);
                stdout
            }
            Outcome::Defer(why) => panic!("handed over: {why:?}"),
        }
    }

    #[test]
    fn children_are_listed_by_path_with_their_stages_and_a_total() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (project, data) = (root.join("ws"), root.join("data"));
        let child = project.join("app");
        let memories = child.join(".memory");
        std::fs::create_dir_all(&memories).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(memories.join("a.md"), format!("{MEMORY}---\n")).unwrap();
        std::fs::write(
            memories.join("b.md"),
            format!("{MEMORY}valid_until: '2026-11-20'\n---\n"),
        )
        .unwrap();
        let registry = format!(
            "{{\"app\": {{\"path\": {}}}}}\n",
            serde_json::to_string(child.to_str().unwrap()).unwrap()
        );
        std::fs::write(data.join("projects.json"), registry).unwrap();
        let env = Env::from_pairs([
            ("MEM_DATA", data.to_str().unwrap()),
            ("MEM_PROJECT", project.to_str().unwrap()),
            ("HOME", root.to_str().unwrap()),
        ]);
        let call = ProjectsChildrenCall {
            env: &env,
            sandboxed: false,
            cwd: &project,
            store: None,
            today: "2026-12-01",
        };
        let out = said(projects_children(&call));
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].starts_with("app\tapp\tlive 1, cold 1, forgotten 0\tlocal\tmodified "),
            "{out}"
        );
        assert_eq!(
            lines[1],
            "total\t1 child\t2 memories (live 1, cold 1, forgotten 0)"
        );
        let sandboxed = ProjectsChildrenCall {
            sandboxed: true,
            ..call
        };
        assert_eq!(said(projects_children(&sandboxed)), "no child projects\n");
    }
}

#[cfg(test)]
mod modified_day_tests {
    use super::modified_day;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn at(seconds: u64, nanos: u32) -> SystemTime {
        UNIX_EPOCH + Duration::new(seconds, nanos)
    }

    #[test]
    fn a_time_gives_its_utc_date() {
        // 2026-12-01 12:00:00 UTC and 2026-12-02 00:00:00 UTC
        assert_eq!(
            modified_day(at(1_796_126_400, 0)).as_deref(),
            Some("2026-12-01")
        );
        assert_eq!(
            modified_day(at(1_796_169_600, 0)).as_deref(),
            Some("2026-12-02")
        );
    }

    #[test]
    fn a_fraction_just_below_midnight_keeps_the_day() {
        // 2026-12-01 23:59:59.5 UTC: a fraction never carries into the next day
        assert_eq!(
            modified_day(at(1_796_169_599, 500_000_000)).as_deref(),
            Some("2026-12-01")
        );
        assert_eq!(
            modified_day(at(1_796_169_599, 998_999_999)).as_deref(),
            Some("2026-12-01")
        );
    }

    #[test]
    fn a_time_before_1970_has_its_date() {
        assert_eq!(
            modified_day(UNIX_EPOCH - Duration::from_secs(1)).as_deref(),
            Some("1969-12-31")
        );
        assert_eq!(modified_day(UNIX_EPOCH).as_deref(), Some("1970-01-01"));
    }
}
