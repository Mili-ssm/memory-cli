//! What a capture window is told: the brief, the claims already recorded, the owner's instruction files and the
//! headless command line (`capture/prompt.py`).
//!
//! The memories reach these functions already loaded, with the date and the lifetimes as parameters, so none
//! reads the clock, the environment or the store; the caller finds the parent folders (`find_parents`) and
//! loads each folder's memories. The two reads here are the instruction files of [`rules_text`].

use crate::config::{Env, account_home};
use crate::headless::{Session, command, permission_path};
use crate::memories::{Memory, standing};
use crate::py::dates::epoch_days;
use crate::py::{squash, universal_newlines};
use std::path::{Path, PathBuf};

pub const RULES_LIMIT: usize = 30_000;
pub const WORK_PLACEHOLDER: &str = "{work}";
/// A recorded.txt line of a parent folder's claim: known, with no handle.
pub const PARENT_LINE: &str = "(parent)\t";
/// Parent lines in recorded.txt: the prompt must not grow with the parents.
pub const MAX_PARENT_LINES: usize = 100;
pub const BRIEF: &str = include_str!("brief.txt");

/// The lines of recorded.txt and the claims by handle (`m:` and `g:`), in the order the lines were made.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Recorded {
    pub lines: Vec<String>,
    pub handles: Vec<(String, String)>,
}

/// An active unconfirmed memory whose validity ended at most `lapsed_days` ago.
fn lapsed(memory: &Memory, today: &str, lapsed_days: i64) -> bool {
    let (Some(now), Some(end)) = (
        epoch_days(today),
        memory.valid_until.as_deref().and_then(epoch_days),
    ) else {
        return false;
    };
    memory.status == "active"
        && standing(memory) == Some("unconfirmed")
        && now - lapsed_days <= end
        && end < now
}

/// The live claims of the folders above a project that hold a `.memory/`, nearest first (`folders` is in that
/// order), the newest first inside one folder, ties by handle. A parent is read whatever its size: an echo
/// recorded as new would count as independent evidence.
#[must_use]
pub fn parent_claims(folders: &[Vec<Memory>], today: &str) -> Vec<String> {
    let mut claims = Vec::new();
    for folder in folders {
        let mut live: Vec<&Memory> = folder.iter().filter(|m| m.is_live(today)).collect();
        live.sort_by(|a, b| {
            let created = |m: &Memory| m.created.clone().unwrap_or_default();
            created(b)
                .cmp(&created(a))
                .then_with(|| a.handle.cmp(&b.handle))
        });
        claims.extend(
            live.iter()
                .map(|m| squash(&m.claim))
                .filter(|c| !c.is_empty()),
        );
    }
    claims
}

/// The lines recorded.txt shows: the first [`MAX_PARENT_LINES`] parent lines (nearest folder first, newest first
/// inside one), then one line that counts the rest. The deterministic drop keeps using every parent claim.
#[must_use]
pub fn listed(recorded: &[String]) -> Vec<String> {
    let parents = recorded
        .iter()
        .filter(|c| c.starts_with(PARENT_LINE))
        .count();
    let Some(left) = parents.checked_sub(MAX_PARENT_LINES).filter(|n| *n > 0) else {
        return recorded.to_vec();
    };
    // the parent lines come last
    let mut shown = recorded[..recorded.len() - left].to_vec();
    shown.push(format!(
        "{PARENT_LINE}... {left} more parent claims are known"
    ));
    shown
}

/// The memories a window is told about, as `recorded.txt` lines and `handles`: the project's memories
/// (`m:<handle>`), the global records of origin transcript (`g:<handle>`), the other live global ones
/// (`(general)`), then the parents' claims as `(parent)\t<claim>`, with no handle, because a parent record is
/// never confirmed, merged or counted from the project.
///
/// A project memory is listed when live, or when an unconfirmed transcript one lapsed at most `project_lapsed_days`
/// ago (a new sighting revives it); a global transcript record when live or lapsed alike (quarantined too).
#[must_use]
pub fn recorded_lines(
    project: &[Memory],
    global: &[Memory],
    parent_claims: &[String],
    today: &str,
    project_lapsed_days: i64,
    global_lapsed_days: i64,
) -> Recorded {
    let mut recorded = Recorded::default();
    for memory in project {
        let claim = squash(&memory.claim);
        let lapsed =
            memory.origin == Some("transcript") && lapsed(memory, today, project_lapsed_days);
        if !claim.is_empty() && (memory.is_live(today) || lapsed) {
            recorded.lines.push(format!("m:{}\t{claim}", memory.handle));
            recorded
                .handles
                .push((format!("m:{}", memory.handle), claim));
        }
    }
    for memory in global {
        let claim = squash(&memory.claim);
        if claim.is_empty() {
            continue;
        }
        let lapsed = lapsed(memory, today, global_lapsed_days);
        if memory.origin == Some("transcript") && (memory.is_live(today) || lapsed) {
            recorded.lines.push(format!("g:{}\t{claim}", memory.handle));
            recorded
                .handles
                .push((format!("g:{}", memory.handle), claim));
        } else if memory.is_live(today) {
            recorded.lines.push(format!("(general)\t{claim}"));
        }
    }
    recorded.lines.extend(
        parent_claims
            .iter()
            .map(|claim| format!("{PARENT_LINE}{claim}")),
    );
    recorded
}

/// The owner's Claude config folder: `CLAUDE_CONFIG_DIR` (a leading `~` expanded) when set and not empty, else
/// `~/.claude`, the home being `Path.home()`'s. `None` without a home: never a path relative to the current folder.
#[must_use]
pub fn config_dir(env: &Env) -> Option<PathBuf> {
    config_dir_for(cfg!(windows), env)
}

fn config_dir_for(windows: bool, env: &Env) -> Option<PathBuf> {
    let home = || account_home(windows, env).filter(|home| home.is_absolute());
    match env.get("CLAUDE_CONFIG_DIR") {
        Some("~") => home(),
        Some(v) if v.starts_with("~/") => home().map(|home| home.join(&v[2..])),
        Some(v) => Some(PathBuf::from(v)),
        None => home().map(|home| home.join(".claude")),
    }
}

/// The first `RULES_LIMIT + 1` characters of a file as Python's text mode reads them, or `""` when it is no file or
/// cannot be read. Never the whole of a huge file.
fn head_of(path: &Path) -> String {
    use std::io::Read;
    if !path.is_file() {
        return String::new();
    }
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path)
        .and_then(|f| f.take(4 * (RULES_LIMIT as u64 + 1)).read_to_end(&mut bytes));
    if read.is_err() {
        return String::new();
    }
    universal_newlines(&String::from_utf8_lossy(&bytes))
        .chars()
        .take(RULES_LIMIT + 1)
        .collect()
}

/// The owner's always-loaded instruction files, each under `## <name>`, the project's first, each cut to
/// [`RULES_LIMIT`] characters; and whether any was cut.
#[must_use]
pub fn rules_text(project: &Path, config_dir: Option<&Path>) -> (String, bool) {
    let mut parts = Vec::new();
    let mut cut = false;
    let personal = config_dir.map(|folder| folder.join("CLAUDE.md"));
    let own = [project.join("CLAUDE.md"), project.join("AGENTS.md")];
    for path in own.into_iter().chain(personal) {
        let mut text = head_of(&path);
        if text.trim_matches(crate::py::is_space).is_empty() {
            continue;
        }
        if text.chars().count() > RULES_LIMIT {
            let kept: String = text.chars().take(RULES_LIMIT).collect();
            text = format!("{}\n[...] cut", kept.trim_end_matches('\n'));
            cut = true;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        parts.push(format!("## {name}\n{}\n", text.trim_end_matches('\n')));
    }
    (parts.join("\n"), cut)
}

/// One session. Only the Read and Write tools exist (no MCP server), allowed inside `work` only (`//` is an
/// absolute path in a permission rule; a new file needs the Edit rule beside Write); no Bash, no web, hooks disabled
/// by `settings`. `work` must be resolved by the caller so the prompt and the rules name the path the session sees
/// (macOS /var is a link to /private/var).
#[must_use]
pub fn session_spec(
    claude: &str,
    work: &Path,
    settings: &Path,
    model: &str,
    max_budget: f64,
) -> Session {
    let rule = |tool: &str| format!("{tool}({}/**)", permission_path(work));
    Session {
        claude: claude.to_owned(),
        prompt: BRIEF.replace(WORK_PLACEHOLDER, &work.to_string_lossy()),
        model: model.to_owned(),
        settings: settings.to_path_buf(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: Some(vec!["Read".to_owned(), "Write".to_owned()]),
        allowed: vec![rule("Read"), rule("Write"), rule("Edit")],
        disallowed: ["Bash", "WebSearch", "WebFetch"]
            .map(str::to_owned)
            .to_vec(),
        max_budget: Some(max_budget),
        agent: None,
    }
}

/// The argv of [`session_spec`].
#[must_use]
pub fn session_cmd(
    claude: &str,
    work: &Path,
    settings: &Path,
    model: &str,
    max_budget: f64,
) -> Vec<String> {
    command(&session_spec(claude, work, settings, model, max_budget))
}

#[cfg(all(test, unix))]
mod tests {
    use super::config_dir_for;
    use crate::config::Env;
    use std::path::PathBuf;

    #[test]
    fn the_personal_folder_follows_the_home_and_is_never_relative() {
        let of = |windows, pairs: &[(&str, &str)]| {
            config_dir_for(windows, &Env::from_pairs(pairs.iter().copied()))
        };
        let at = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            of(true, &[("USERPROFILE", "/u"), ("HOME", "/h")]),
            at("/u/.claude")
        );
        assert_eq!(of(false, &[("HOME", "/h")]), at("/h/.claude"));
        assert_eq!(of(true, &[("CLAUDE_CONFIG_DIR", "/c")]), at("/c"));
        assert_eq!(of(true, &[]), None);
        assert_eq!(
            of(false, &[("HOME", "rel"), ("CLAUDE_CONFIG_DIR", "~/c")]),
            None
        );
    }
}
