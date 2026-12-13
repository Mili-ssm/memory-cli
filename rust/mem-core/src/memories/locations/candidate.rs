//! The consent of the owner's `link-remotes` file (`locations._link_candidate`, `project_links.matches_pattern`):
//! whether a project may be linked to the store by its remotes. Reads only. Any doubt refuses, because the store
//! is pushed to the owner's private remote; a doubt about Python's own reading is [`Refusal::Python`].

use super::Refusal;
use super::git::{is_submodule, tracked_listing};
use super::links::{find_by_remote, read_links_checked};
use super::remote::git_remotes_all;
use crate::config::{self, Env};
use crate::files::resolve;
use crate::py::{splitlines, strip};
use std::path::Path;

/// The file of the owner's patterns, in the configuration folder.
pub const LINK_REMOTES_FILE: &str = "link-remotes";

/// `config_lines(env, "link-remotes")`: empty when the file is missing or unreadable.
fn patterns(env: &Env) -> Vec<String> {
    let Some(base) = config::config_dir(env) else {
        return Vec::new();
    };
    std::fs::read(base.join(LINK_REMOTES_FILE))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|text| splitlines(&text).into_iter().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// One element of an `fnmatch` pattern.
enum Piece {
    Star,
    Any,
    Char(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

/// The pieces of `pattern` as `fnmatch.translate` reads them. `None` for a class this port does not read the way
/// Python does (a backslash, a hyphen at an edge, an operator character, a reversed range).
fn pieces(pattern: &str) -> Option<Vec<Piece>> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => {
                if !matches!(out.last(), Some(Piece::Star)) {
                    out.push(Piece::Star);
                }
            }
            '?' => out.push(Piece::Any),
            '[' => {
                let mut j = i;
                if chars.get(j) == Some(&'!') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j >= chars.len() {
                    out.push(Piece::Char('['));
                    continue;
                }
                let mut body = &chars[i..j];
                let negated = body.first() == Some(&'!');
                if negated {
                    body = &body[1..];
                }
                if body.is_empty()
                    || body.iter().any(|c| matches!(c, '\\' | '&' | '~' | '|'))
                    || body.first() == Some(&'-')
                    || body.last() == Some(&'-')
                {
                    return None;
                }
                let mut ranges = Vec::new();
                let mut k = 0;
                while k < body.len() {
                    if body.get(k + 1) == Some(&'-') && k + 2 < body.len() {
                        if body[k] > body[k + 2] {
                            return None;
                        }
                        ranges.push((body[k], body[k + 2]));
                        k += 3;
                    } else {
                        ranges.push((body[k], body[k]));
                        k += 1;
                    }
                }
                out.push(Piece::Class { negated, ranges });
                i = j + 1;
            }
            c => out.push(Piece::Char(c)),
        }
    }
    Some(out)
}

fn is_match(pieces: &[Piece], text: &[char]) -> bool {
    match pieces.split_first() {
        None => text.is_empty(),
        Some((Piece::Star, rest)) => (0..=text.len()).any(|n| is_match(rest, &text[n..])),
        Some((piece, rest)) => text.split_first().is_some_and(|(c, tail)| {
            let fits = match piece {
                Piece::Any => true,
                Piece::Char(want) => want == c,
                Piece::Class { negated, ranges } => {
                    ranges.iter().any(|(lo, hi)| (lo..=hi).contains(&c)) != *negated
                }
                Piece::Star => false,
            };
            fits && is_match(rest, tail)
        }),
    }
}

/// `matches_pattern`: blank and `#` lines are skipped, a `!` line excludes; true when a plain line matches the
/// remote (compared in lower case) and no `!` line does. `None` when a line is not plain ASCII or has a class this
/// port does not read as Python does.
fn matches_pattern(remote: &str, lines: &[String]) -> Option<bool> {
    let text: Vec<char> = remote.to_lowercase().chars().collect();
    let mut included = false;
    for raw in lines {
        let line = strip(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.is_ascii() {
            return None;
        }
        let (negated, pattern) = match line.strip_prefix('!') {
            Some(rest) => (true, strip(rest)),
            None => (false, line),
        };
        if is_match(&pieces(&pattern.to_lowercase())?, &text) {
            if negated {
                return Some(false);
            }
            included = true;
        }
    }
    Some(included)
}

const SLUG_MAX: usize = 60;

/// `project_links.slug_from`: `<owner>-<repo>` of the remote, else the folder name, else `project`.
pub fn slug_from(remote: Option<&str>, folder_name: &str) -> String {
    let tail = remote.filter(|r| !r.is_empty()).map(|r| {
        let parts: Vec<&str> = r.split('/').collect();
        parts[parts.len().saturating_sub(2)..].join("-")
    });
    for text in tail.iter().map(String::as_str).chain([folder_name]) {
        let kept: String = text
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
            .take(SLUG_MAX)
            .collect();
        let slug = kept.trim_matches('-');
        if !slug.is_empty() {
            return slug.to_owned();
        }
    }
    "project".to_owned()
}

/// The slug the link would get when `project` may be linked by its remotes; `None` when any condition of the
/// consent fails.
///
/// # Errors
/// [`Refusal::Python`] where this port cannot read what Python reads (a remote or a store file in an odd shape).
pub fn link_candidate(
    env: &Env,
    sandboxed: bool,
    project: &Path,
    store: Option<&Path>,
) -> Result<Option<String>, Refusal> {
    let globs = patterns(env);
    let Some(store) = store.filter(|s| s.is_dir() && !sandboxed && !globs.is_empty()) else {
        return Ok(None);
    };
    if env.get("MEM_SANDBOX") == Some("1") {
        return Ok(None);
    }
    let remotes = match git_remotes_all(project, env)? {
        Some(remotes) if !remotes.is_empty() => remotes,
        _ => return Ok(None),
    };
    for remote in &remotes {
        match matches_pattern(remote, &globs) {
            Some(true) => {}
            Some(false) => return Ok(None),
            None => {
                return Err(Refusal::Python(
                    "a link-remotes pattern this port does not read".to_owned(),
                ));
            }
        }
    }
    // `_store_allows`: a damaged link file could hide an unlinked mark, and a mark the owner left by undoing a link
    let (links, clean) = read_links_checked(store)?;
    match clean {
        Some(true) => {}
        Some(false) => return Ok(None),
        None => {
            return Err(Refusal::Python(
                "a store file this port does not read".to_owned(),
            ));
        }
    }
    if remotes.iter().any(|r| find_by_remote(&links, r).is_some()) || is_submodule(project, env) {
        return Ok(None);
    }
    if std::fs::symlink_metadata(project.join(crate::memories::PROJECT_DIR)).is_ok()
        && !tracked_listing(project).is_some_and(|listing| listing.is_empty())
    {
        return Ok(None);
    }
    let folder = resolve(project);
    let name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    Ok(Some(slug_from(remotes.first().map(String::as_str), name)))
}

#[cfg(test)]
mod tests {
    use super::matches_pattern;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn patterns_follow_fnmatch_with_exclusions() {
        let all = lines(&["# note", "", "github.com/Me/*", "!github.com/me/secret*"]);
        assert_eq!(matches_pattern("github.com/me/app", &all), Some(true));
        assert_eq!(
            matches_pattern("github.com/me/secret-app", &all),
            Some(false)
        );
        assert_eq!(matches_pattern("gitlab.com/me/app", &all), Some(false));
        let classes = lines(&["git?ub.com/[a-m]e/[!x]*", "x[y"]);
        assert_eq!(matches_pattern("github.com/me/app", &classes), Some(true));
        assert_eq!(matches_pattern("github.com/me/xapp", &classes), Some(false));
        assert_eq!(matches_pattern("x[y", &classes), Some(true));
    }

    #[test]
    fn a_pattern_this_port_does_not_read_is_unknown() {
        for odd in ["a[b-]", "a[-z]", "a[z-a]", "é*", "a[\\]]"] {
            assert_eq!(matches_pattern("a", &lines(&[odd])), None, "{odd}");
        }
    }
}
