//! `mem project-synthesis list` and `confirm` (`commands/synthesis.py` `_ps_list`, `_ps_confirm`;
//! `syntheses/project.py` `confirm_part`): the parts with their freshness, and a new stamp (today, the current
//! commit) for one part, its text unchanged.
//!
//! The decisions come first and any of them can hand the call to Python before anything is printed or written: the
//! project, the files that load, the symlink guard, the paths of the part. Python takes no write lock, writes no usage
//! line and refreshes no registry for these commands.

use super::load::{self, Loaded, Part};
use super::{FOLDER, NAMES, Outcome, locate, plan, stale_warning, tree, write};
use crate::config::Env;
use crate::files;
use crate::memories::{defer_unported, done};
use crate::notes::synthesis::{bumped, headings};
use crate::platform::safe_io;
use crate::py;
use std::fmt::Write as _;
use std::path::Path;

/// Python's `NO_COMMIT`, as `confirm` prints it.
const NO_COMMIT: &str = "no-commit";

/// Runs `mem project-synthesis list`: the answer, or `Defer` before anything was printed.
#[must_use]
pub fn list_parts(env: &Env, cwd: Option<&Path>) -> Outcome {
    match list(env, cwd) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn list(env: &Env, cwd: Option<&Path>) -> Result<Outcome, Outcome> {
    let (memory, top, _) = locate(env, cwd)?;
    let loaded = load::load_each(&memory).or_else(defer_unported)?;
    let (mut out, mut err) = (String::new(), String::new());
    for (name, parts) in &loaded.found {
        for part in parts {
            let state = tree::freshness(&top, part.commit.as_deref(), &part.paths);
            let _ = writeln!(
                out,
                "p:{name}#{}\t{}\t{}",
                part.handle,
                state.word(),
                part.heading
            );
        }
    }
    for (path, error) in &loaded.broken {
        let _ = writeln!(err, "mem: skipped {path}: {error}");
    }
    Ok(done(out, err, i32::from(!loaded.broken.is_empty())))
}

/// `mem: <message>` on stderr and the exit code of a refusal.
fn refused(message: &str, code: i32) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), code)
}

/// `_split_part_ref`: the name and the handle; `Err` for a handle that is empty after `#`.
fn split_ref(reference: &str) -> Result<(&str, Option<&str>), Outcome> {
    let text = reference.strip_prefix("p:").unwrap_or(reference);
    match text.split_once('#') {
        Some((_, "")) => Err(refused(
            &format!(
                "{} has an empty part handle after `#`",
                py::repr::repr(reference)
            ),
            2,
        )),
        Some((name, handle)) => Ok((name, Some(handle))),
        None => Ok((text, None)),
    }
}

/// `_existing_parts`.
pub(super) fn existing(loaded: &Loaded) -> String {
    let all: Vec<String> = loaded
        .found
        .iter()
        .flat_map(|(name, parts)| parts.iter().map(move |p| format!("p:{name}#{}", p.handle)))
        .collect();
    if all.is_empty() {
        "none yet".to_owned()
    } else {
        all.join("; ")
    }
}

/// `_check_paths` of the paths a part covers, for a part that loaded: the refusal Python words, or `None`.
fn path_refusal(top: &Path, paths: &[String]) -> Result<Option<String>, Outcome> {
    for path in paths {
        if plan::bad_path(path) {
            return Ok(Some(format!(
                "invalid path {}: relative, `/`-separated, no `,` or `|`, not in .memory/",
                py::repr::repr(path)
            )));
        }
        // a drive-relative path (`C:x`) makes Python's join leave the tree: Python's to refuse
        if cfg!(windows) && path.contains(':') {
            return defer_unported("a path Python joins differently");
        }
        if !top.join(path).exists() {
            let Some(name) = top.file_name().and_then(|n| n.to_str()) else {
                return defer_unported("a working tree whose name Python words differently");
            };
            return Ok(Some(format!(
                "the path {} does not exist in {name}",
                py::repr::repr(path)
            )));
        }
    }
    Ok(None)
}

/// Runs `mem project-synthesis confirm`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn confirm_part(env: &Env, cwd: Option<&Path>, reference: &str, today: &str) -> Outcome {
    match confirm(env, cwd, reference, today) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn confirm(
    env: &Env,
    cwd: Option<&Path>,
    reference: &str,
    today: &str,
) -> Result<Outcome, Outcome> {
    let (memory, top, head) = locate(env, cwd)?;
    let (name, handle) = match split_ref(reference) {
        Ok(split) => split,
        Err(refusal) => return Ok(refusal),
    };
    let loaded = load::load_each(&memory).or_else(defer_unported)?;
    let broken = format!("{FOLDER}/{name}.md");
    if let Some((path, error)) = loaded.broken.iter().find(|(path, _)| *path == broken) {
        return Ok(refused(&format!("{path} cannot be read: {error}"), 1));
    }
    let part = handle.and_then(|handle| {
        loaded
            .parts(name)?
            .iter()
            .find(|part| part.handle == handle)
    });
    let (Some(part), Some(handle)) = (part, handle) else {
        return Ok(refused(
            &format!(
                "no part {}; parts that exist: {}",
                py::repr::repr(reference),
                existing(&loaded)
            ),
            1,
        ));
    };
    let Some(&name) = NAMES.iter().find(|known| **known == name) else {
        return defer_unported("a name Python refuses");
    };
    let path = memory.join(FOLDER).join(format!("{name}.md"));
    if safe_io::refuse_symlink_chain(&memory, &path).is_err() {
        return defer_unported("a path Python refuses");
    }
    if let Some(why) = path_refusal(&top, &part.paths)? {
        return Ok(refused(
            &format!(
                "{why}; confirming would stamp a false fresh: write the part again with new paths"
            ),
            2,
        ));
    }
    let text = restamped(&path, part, head.as_deref(), today)?;
    if let Err(error) = write(&memory.join(FOLDER), &path, &text) {
        return Ok(done(
            String::new(),
            format!("mem: {}\n", files::io_error(&error.0, &error.1).message),
            1,
        ));
    }
    let uncommitted = head
        .as_deref()
        .is_some_and(|h| tree::changed(&top, h, &part.paths));
    let reference = format!("p:{name}#{handle}");
    let warning = if uncommitted {
        stale_warning(&reference)
    } else {
        String::new()
    };
    let stdout = format!(
        "{reference}\tconfirmed at {}\n",
        head.as_deref().unwrap_or(NO_COMMIT)
    );
    Ok(done(stdout, warning, 0))
}

/// The file's text with the stamp of `part` renewed and `updated` set to `today`.
fn restamped(path: &Path, part: &Part, head: Option<&str>, today: &str) -> Result<String, Outcome> {
    let Some(text) = std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return defer_unported("a synthesis that cannot be read");
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    let first = frontmatter_lines(&text);
    let found = headings(&lines, first);
    let Some(n) = found.iter().position(|(at, _)| at + 1 == part.line) else {
        return defer_unported("a part this port cannot place");
    };
    let end = found.get(n + 1).map_or(lines.len(), |(next, _)| *next);
    let Some(last) = (found[n].0 + 1..end)
        .rev()
        .find(|&k| !py::strip(lines[k]).is_empty())
    else {
        return defer_unported("a part this port cannot place");
    };
    let stamp = plan::stamp(&part.paths, today, head);
    lines[last] = &stamp;
    Ok(bumped(&lines.join("\n"), today))
}

/// The number of lines the frontmatter takes (`_scan`'s `first`).
fn frontmatter_lines(text: &str) -> usize {
    crate::frontmatter::split(text).map_or(0, |parts| text[..parts.end()].matches('\n').count())
}
