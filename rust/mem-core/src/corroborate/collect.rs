//! Which projects and memories count, and the lessons a pass looks at (`counted_projects`, `project_memories`,
//! `collect`).

use crate::memories::{Memory, Scope, standing};
use crate::py::dates::epoch_days;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::BuildHasher;
use std::path::{Component, Path, PathBuf};

pub const MAX_LESSONS: usize = 150;

/// A counted project: its path and its `project_key` (the hash that names it in a sighting).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub path: PathBuf,
    pub key: String,
}

/// What one project gives to [`collect`].
#[derive(Debug, Clone)]
pub struct ProjectMemories {
    pub project: Project,
    /// The `lapsed` lifetime in force for this project's memories, in days.
    pub lapsed: Option<i64>,
    /// The memories its repository does not commit ([`repository_free`]).
    pub memories: Vec<Memory>,
}

#[derive(Debug, Clone)]
pub struct Lesson {
    /// `g:<handle>` or `p<n>:<handle>`: no project name reaches the model.
    pub id: String,
    pub scope: Scope,
    pub project: Option<Project>,
    pub memory: Memory,
}

impl Lesson {
    /// `"general"` for a global record, else the record's reach (`project` when unset).
    pub(super) fn reach(&self) -> &str {
        match self.scope {
            Scope::Global => "general",
            Scope::Project => self.memory.reach.unwrap_or("project"),
        }
    }
}

/// The order pathlib sorts paths in: part by part, without regard to case on Windows.
pub(super) fn path_order(a: &Path, b: &Path) -> Ordering {
    if cfg!(windows) {
        let folded = |p: &Path| -> Vec<String> {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
                .collect()
        };
        folded(a).cmp(&folded(b))
    } else {
        a.cmp(b)
    }
}

/// The registered projects that count, sorted (`registry`: the paths of `Locations::registry`). `memory_folder` answers, for a project that exists, is not under a
/// temporary folder and holds a memory folder, that folder resolved; `None` otherwise. Clones that resolve to one
/// memory folder (a linked project) are one project: the first path in order stands.
pub fn counted_projects<'a>(
    registry: impl IntoIterator<Item = &'a Path>,
    mut memory_folder: impl FnMut(&Path) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    // as `Path(raw)` holds it: no `.` parts, no doubled or trailing separator
    let mut paths: Vec<PathBuf> = registry
        .into_iter()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| {
            path.components()
                .filter(|part| !matches!(part, Component::CurDir))
                .collect()
        })
        .collect();
    paths.sort_by(|a, b| path_order(a, b));
    paths.dedup_by(|a, b| path_order(a, b).is_eq());
    let mut folders = HashSet::new();
    paths.retain(|path| memory_folder(path).is_some_and(|folder| folders.insert(folder)));
    paths
}

/// The project memories corroboration may use: never one its repository commits. `tracked` holds the handles git
/// tracks; `None` means that every one counts as tracked.
#[must_use]
pub fn repository_free<S: BuildHasher>(
    memories: Vec<Memory>,
    tracked: Option<&HashSet<String, S>>,
) -> Vec<Memory> {
    let Some(tracked) = tracked else {
        return Vec::new();
    };
    memories
        .into_iter()
        .filter(|m| !tracked.contains(&m.handle))
        .collect()
}

/// An active transcript lesson, live or unconfirmed and lapsed for at most `lapsed` days.
fn readable(m: &Memory, today: &str, lapsed: Option<i64>) -> bool {
    if m.error.is_some() || m.status != "active" || m.origin != Some("transcript") {
        return false;
    }
    if m.is_live(today) {
        return true;
    }
    let past = m
        .valid_until
        .as_deref()
        .and_then(epoch_days)
        .zip(epoch_days(today))
        .map(|(end, now)| now - end);
    standing(m) == Some("unconfirmed")
        && past.is_some_and(|days| 0 < days && days <= lapsed.unwrap_or(0))
}

/// Newest first, then by handle; a record with no date counts as the oldest day there is.
fn newest_first(lessons: &mut [Lesson]) {
    let day = |x: &Lesson| {
        x.memory
            .created
            .clone()
            .unwrap_or_else(|| "0001-01-01".to_owned())
    };
    lessons.sort_by(|a, b| a.memory.handle.cmp(&b.memory.handle));
    lessons.sort_by_cached_key(|x| std::cmp::Reverse(day(x)));
}

/// The lessons of a pass: the readable project records that are neither `promote: no` nor linked to a global record,
/// and the readable global records; newest first, cut at [`MAX_LESSONS`]. `global_lapsed` is the `lapsed` lifetime
/// of the global records, `today` an ISO date.
#[must_use]
pub fn collect(
    projects: Vec<ProjectMemories>,
    global: Vec<Memory>,
    today: &str,
    global_lapsed: Option<i64>,
) -> Vec<Lesson> {
    let mut out = Vec::new();
    for (n, one) in projects.into_iter().enumerate() {
        let ProjectMemories {
            project,
            lapsed,
            memories,
        } = one;
        out.extend(
            memories
                .into_iter()
                .filter(|m| {
                    readable(m, today, lapsed)
                        && m.promote != Some("no")
                        && m.general.as_deref().is_none_or(str::is_empty)
                })
                .map(|memory| Lesson {
                    id: format!("p{}:{}", n + 1, memory.handle),
                    scope: Scope::Project,
                    project: Some(project.clone()),
                    memory,
                }),
        );
    }
    out.extend(
        global
            .into_iter()
            .filter(|m| readable(m, today, global_lapsed))
            .map(|memory| Lesson {
                id: format!("g:{}", memory.handle),
                scope: Scope::Global,
                project: None,
                memory,
            }),
    );
    newest_first(&mut out);
    out.truncate(MAX_LESSONS);
    out
}
