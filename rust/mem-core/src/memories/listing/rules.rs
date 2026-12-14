//! `mem rules` without `--read` and `--unread` (`cmd_rules`, `_rules_print`, `_rules_more`, `_rules_unready_sentence`).

use super::super::command::scope;
use super::super::curation::{Attempts, Fill, project_key};
use super::super::rules::{Choice, choose, failed_after_load, more_lines, parts};
use super::super::search::marks_at_start;
use super::super::{Memory, Outcome, PROJECT_DIR, Scope, defer_unported, done};
use super::no_read_errors;
use crate::config::{Env, data_dir};
use crate::files::resolve;
use std::path::{Path, PathBuf};

const RULES_OFF_NOTICE: &str = "Loaded rules are switched off (plugin option loaded_rules): nothing below loads at session start.";

/// What `--more` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More<'a> {
    /// Not asked: the rules block.
    No,
    /// `--more`: every lesson left out.
    All,
    /// `--more TOPIC`.
    Topic(&'a str),
}

/// What a call needs: the environment, the working folder, the store when it is a folder, the day, `--more` and
/// `--layout`.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
    pub more: More<'a>,
    pub layout: Option<&'a str>,
}

/// `_rules_unready_sentence`: the line about the established lessons that have no short form yet, and who writes
/// it; `stuck` of them are lessons the automatic fill will not write.
fn unready_sentence(unready: usize, stuck: usize, off: bool) -> String {
    let base = format!(
        "{unready} established lesson{} no short form yet",
        if unready == 1 { " has" } else { "s have" }
    );
    let last_shown = "(mem-corroborate status shows the last one).";
    if off {
        format!("{base}.")
    } else if stuck == unready {
        let who = if stuck == 1 {
            "it, so it needs"
        } else {
            "them, so they need"
        };
        format!("{base}: the automatic fill will not write {who} curation (mem curate).")
    } else if stuck > 0 {
        let needs = if stuck == 1 { "needs" } else { "need" };
        let others = if unready - stuck == 1 {
            "other"
        } else {
            "others"
        };
        format!(
            "{base}: {stuck} {needs} curation (mem curate), the background pass writes the {others} when auto_capture is on {last_shown}"
        )
    } else {
        format!("{base}: the background pass writes them when auto_capture is on {last_shown}")
    }
}

fn lines_of(lines: &[String]) -> String {
    lines.iter().fold(String::new(), |mut out, line| {
        out.push_str(line);
        out.push('\n');
        out
    })
}

/// What the call read: the memories of both scopes, the project's marked `from repository` where git tracks them,
/// and the project root.
struct Loaded {
    project: Vec<Memory>,
    global: Vec<Memory>,
    root: Option<PathBuf>,
}

fn load(call: &Call<'_>) -> Result<Loaded, Outcome> {
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    no_read_errors(&scopes.project)?;
    no_read_errors(&scopes.global)?;
    let mut project = scopes.project;
    if let (Some(root), Some(folder)) = (&scopes.root, &scopes.project_folder) {
        let marks = marks_at_start(root, *folder == root.join(PROJECT_DIR));
        for memory in project.iter_mut().filter(|m| marks.marks(&m.handle)) {
            memory.mark_repository();
        }
    }
    Ok(Loaded {
        project,
        global: scopes.global,
        root: scopes.root,
    })
}

/// `_rules_stuck`: how many established lessons without a short form the automatic fill will not write (none while
/// the loaded rules are off: the pass skips the fill then).
fn stuck(
    call: &Call<'_>,
    choice: &Choice<'_>,
    root: Option<&Path>,
    off: bool,
) -> Result<usize, Outcome> {
    if off || choice.unready == 0 {
        return Ok(0);
    }
    let Ok(attempts) = Attempts::read(data_dir(call.env).as_deref()) else {
        return defer_unported("a fill attempts file only Python's json reads");
    };
    let key = match root {
        Some(root)
            if choice
                .unready_lessons
                .iter()
                .any(|m| m.scope == Scope::Project) =>
        {
            match project_key(&resolve(root)) {
                Some(key) => Some(key),
                None => return defer_unported("a project path that is not UTF-8"),
            }
        }
        _ => None,
    };
    let mut count = 0;
    for memory in &choice.unready_lessons {
        let fill = match memory.scope {
            // `_rules_stuck` skips a project lesson without a root; `scope::load` reads none then.
            Scope::Project if root.is_none() => continue,
            Scope::Project => Fill {
                attempts: &attempts,
                project_key: key.as_deref(),
                tracked: None,
            },
            Scope::Global => Fill {
                attempts: &attempts,
                project_key: None,
                tracked: None,
            },
        };
        match fill.wont_write(memory, call.today) {
            Ok(true) => count += 1,
            Ok(false) => {}
            Err(_) => return defer_unported("a fill attempt count beyond 64 bits"),
        }
    }
    Ok(count)
}

/// Runs `mem rules`: the text, or the reason Python must answer.
#[must_use]
pub fn rules(call: &Call<'_>) -> Outcome {
    let Loaded {
        project,
        global,
        root,
    } = match load(call) {
        Ok(loaded) => loaded,
        Err(outcome) => return outcome,
    };
    let choice = choose(&project, &global, call.today);
    let off = call.env.get_exact("MEM_LOADED_RULES") == Some("off");
    let stuck = match stuck(call, &choice, root.as_deref(), off) {
        Ok(stuck) => stuck,
        Err(outcome) => return outcome,
    };
    let unready = unready_sentence(choice.unready, stuck, off);
    let mut out = String::new();
    if off {
        out.push_str(RULES_OFF_NOTICE);
        out.push('\n');
    }
    match call.more {
        More::No => {
            let Ok(parts) = parts(&choice, &global, call.layout, call.today, call.env) else {
                return Outcome::unported("a digest Python reads differently");
            };
            if parts.block.is_empty() {
                out.push_str("No rules loaded.\n");
            } else {
                out.push_str(&lines_of(&parts.block));
            }
            out.push_str(&lines_of(&parts.index));
            if parts.block.is_empty() && choice.unready > 0 {
                out.push_str(&unready);
                out.push('\n');
            }
            let failed = failed_after_load(&choice);
            if !failed.is_empty() {
                out.push_str("Failed after it loaded:\n");
                out.push_str(&lines_of(&failed));
            }
        }
        more => {
            let topic = match more {
                More::Topic(topic) => Some(topic),
                _ => None,
            };
            out.push_str(&lines_of(&more_lines(&choice, topic)));
            if choice.unready > 0 {
                out.push_str(&unready);
                out.push('\n');
            }
        }
    }
    done(out, String::new(), 0)
}

#[cfg(test)]
mod tests {
    use super::unready_sentence;

    #[test]
    fn the_sentence_names_who_writes_the_short_forms() {
        let words = |unready, stuck, off| unready_sentence(unready, stuck, off);
        assert_eq!(
            words(1, 0, true),
            "1 established lesson has no short form yet."
        );
        assert_eq!(
            words(2, 2, false),
            "2 established lessons have no short form yet: the automatic fill will not write them, so they need curation (mem curate)."
        );
        assert!(words(1, 1, false).contains("write it, so it needs curation"));
        assert!(words(3, 1, false).contains(
            ": 1 needs curation (mem curate), the background pass writes the others when"
        ));
        assert!(words(2, 1, false).contains("writes the other when"));
        assert!(words(3, 2, false).contains(": 2 need curation"));
        assert!(words(2, 0, false).ends_with(": the background pass writes them when auto_capture is on (mem-corroborate status shows the last one)."));
    }
}
