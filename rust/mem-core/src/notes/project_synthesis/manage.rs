//! `mem project-synthesis list` and `confirm` (`commands/synthesis.py` `_ps_list`, `_ps_confirm`;
//! `syntheses/project.py` `confirm_part`): the parts with their freshness, and a new stamp (today, the current
//! commit) for one part, its text unchanged.
//!
//! The decisions come first: the project, the files that load, the symlink guard, the paths of the part. No write
//! lock, usage line or registry refresh for these commands.

use super::load::{self, Loaded, Part};
use super::{
    FOLDER, Located, Outcome, check_paths, file_text, locate, plan, refusal as refused,
    stale_warning, tree, write,
};
use crate::config::Env;
use crate::files;
use crate::memories::done;
use crate::notes::synthesis::{bumped, headings};
use crate::platform::safe_io;
use crate::py;
use std::fmt::Write as _;
use std::path::Path;

/// Python's `NO_COMMIT`, as `confirm` prints it.
const NO_COMMIT: &str = "no-commit";

/// Runs `mem project-synthesis list`: the answer.
#[must_use]
pub fn list_parts(env: &Env, cwd: Option<&Path>) -> Outcome {
    match locate(env, cwd) {
        Ok(located) => list(&located),
        Err(answer) => answer,
    }
}

fn list(located: &Located) -> Outcome {
    let Located { memory, top, .. } = located;
    let loaded = load::load_each(memory);
    let (mut out, mut err) = (String::new(), String::new());
    for (name, parts) in &loaded.found {
        for part in parts {
            let state = tree::freshness(top, part.commit.as_deref(), &part.paths);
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
    done(out, err, i32::from(!loaded.broken.is_empty()))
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

/// Runs `mem project-synthesis confirm`: the answer.
#[must_use]
pub fn confirm_part(env: &Env, cwd: Option<&Path>, reference: &str, today: &str) -> Outcome {
    match locate(env, cwd) {
        Ok(located) => confirm(&located, reference, today).unwrap_or_else(|answer| answer),
        Err(answer) => answer,
    }
}

fn confirm(located: &Located, reference: &str, today: &str) -> Result<Outcome, Outcome> {
    let Located { memory, top, head } = located;
    let (name, handle) = match split_ref(reference) {
        Ok(split) => split,
        Err(refusal) => return Ok(refusal),
    };
    let loaded = load::load_each(memory);
    let broken = format!("{FOLDER}/{name}.md");
    if let Some((path, error)) = loaded.broken.iter().find(|(path, _)| *path == broken) {
        return Ok(refused(&format!("{path} cannot be read: {error}"), 1));
    }
    let found = loaded.found.iter().find(|(known, _)| *known == name);
    let part = found.zip(handle).and_then(|(&(name, ref parts), handle)| {
        parts
            .iter()
            .find(|part| part.handle == handle)
            .map(|part| (name, handle, part))
    });
    let Some((name, handle, part)) = part else {
        return Ok(refused(
            &format!(
                "no part {}; parts that exist: {}",
                py::repr::repr(reference),
                existing(&loaded)
            ),
            1,
        ));
    };
    let path = memory.join(FOLDER).join(format!("{name}.md"));
    if let Err(why) = safe_io::refuse_symlink_chain(memory, &path) {
        return Ok(refused(&format!("refused: {why}"), 2));
    }
    if let Err(why) = check_paths(top, &part.paths) {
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
        .is_some_and(|h| tree::changed(top, h, &part.paths));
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
    let text = file_text(path).map_err(|why| refused(&why, 1))?;
    let changed = || refused("the file changed while it was read; run it again", 1);
    let mut lines: Vec<&str> = text.split('\n').collect();
    let first = frontmatter_lines(&text);
    let found = headings(&lines, first);
    let Some(n) = found.iter().position(|(at, _)| at + 1 == part.line) else {
        return Err(changed());
    };
    let end = found.get(n + 1).map_or(lines.len(), |(next, _)| *next);
    let Some(last) = (found[n].0 + 1..end)
        .rev()
        .find(|&k| !py::strip(lines[k]).is_empty())
    else {
        return Err(changed());
    };
    let stamp = plan::stamp(&part.paths, today, head);
    lines[last] = &stamp;
    Ok(bumped(&lines.join("\n"), today))
}

/// The number of lines the frontmatter takes (`_scan`'s `first`).
fn frontmatter_lines(text: &str) -> usize {
    crate::frontmatter::split(text).map_or(0, |parts| text[..parts.end()].matches('\n').count())
}
