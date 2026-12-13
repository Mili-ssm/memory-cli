//! A git remote as the store knows it (`project_links.normalize_remote`, `locations.git_remotes`): host and path
//! in lower case, nothing that identifies a person.

use super::Refusal;
use super::git::url_lines;
use crate::config::Env;
use crate::py::strip;
use std::collections::HashMap;
use std::path::Path;

/// `_SCP_FORM`: `[user@]host:path` with a host of two or more characters and no `//` after the colon.
fn scp_form(url: &str) -> Option<(&str, &str)> {
    let rest = match url.find(['@', ':', '/']) {
        Some(at) if url.as_bytes()[at] == b'@' && at > 0 => &url[at + 1..],
        _ => url,
    };
    let (host, path) = rest.split_once(':')?;
    let host_ok = host.chars().count() >= 2 && !host.contains(['/', '@']);
    (host_ok && !path.starts_with("//") && !path.is_empty() && !path.contains('\n'))
        .then_some((host, path))
}

/// `urlsplit(url)`: the lower-case `hostname` and the `path`; `None` for a scheme-less text, `file`, no host or a
/// bracket mismatch (Python's `ValueError`).
fn url_host_path(url: &str) -> Option<(String, String)> {
    let url: String = url
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    let mut scheme = String::new();
    if let Some(i) = rest.find(':')
        && i > 0
        && rest.starts_with(|c: char| c.is_ascii_alphabetic())
        && rest[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        scheme = rest[..i].to_lowercase();
        rest = &rest[i + 1..];
    }
    let mut netloc = "";
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = &after[..end];
        rest = &after[end..];
        if netloc.contains('[') != netloc.contains(']') {
            return None;
        }
    }
    let path = rest.split(['#', '?']).next().unwrap_or_default();
    let hostinfo = netloc.rsplit_once('@').map_or(netloc, |(_, tail)| tail);
    let host = hostinfo.split(':').next().unwrap_or_default();
    (scheme != "file" && !host.is_empty()).then(|| (host.to_lowercase(), path.to_owned()))
}

fn is_host(host: &str) -> bool {
    let label = |l: &str| {
        !l.is_empty()
            && l.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    host == "localhost" || (host.contains('.') && host.split('.').all(label))
}

fn is_segment(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'~' | b'-')
        })
}

/// `normalize_remote`: `host/path` in lower case without scheme, user, port, `.git` or trailing slash; `None` when
/// the text is not a plain dotted host with plain path segments.
pub(crate) fn normalize_remote(url: &str) -> Option<String> {
    let url = strip(url);
    let (host, path) = if url.contains("://") {
        url_host_path(url)?
    } else {
        let (host, path) = scp_form(url)?;
        (host.to_owned(), path.to_owned())
    };
    let host = host.to_lowercase();
    let path = strip(&path).to_lowercase();
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
    (is_host(&host) && path.split('/').all(is_segment)).then(|| format!("{host}/{path}"))
}

/// `git_remotes`: the normalized remotes of the repository at `project`, `origin` first, then the others by name.
/// `Ok(None)` when git fails or times out. A URL whose reading depends on Python's version (a control character, a
/// bracket) is [`Refusal::Python`].
pub(crate) fn git_remotes(project: &Path, env: &Env) -> Result<Option<Vec<String>>, Refusal> {
    remotes_of(project, env, false)
}

/// `git_remotes(all_or_none=True)`: a remote that does not normalize makes the answer empty, because the caller
/// must not decide on a part of the remotes.
pub(super) fn git_remotes_all(project: &Path, env: &Env) -> Result<Option<Vec<String>>, Refusal> {
    remotes_of(project, env, true)
}

fn remotes_of(
    project: &Path,
    env: &Env,
    all_or_none: bool,
) -> Result<Option<Vec<String>>, Refusal> {
    let lines = if project.is_dir() {
        let Some(lines) = url_lines(project, env) else {
            return Ok(None);
        };
        lines
    } else {
        Vec::new()
    };
    let mut found: HashMap<&str, Vec<String>> = HashMap::new();
    for line in &lines {
        let (key, url) = line.split_once(' ').unwrap_or((line, ""));
        if url.chars().any(|c| c.is_control() && !c.is_whitespace()) || url.contains(['[', ']']) {
            return Err(Refusal::Python(
                "a remote URL with brackets or control characters".to_owned(),
            ));
        }
        let name = key.strip_prefix("remote.").unwrap_or(key);
        let name = name.strip_suffix(".url").unwrap_or(name);
        if let Some(norm) = normalize_remote(url) {
            found.entry(name).or_default().push(norm);
        } else if all_or_none {
            return Ok(Some(Vec::new()));
        }
    }
    let mut names: Vec<&str> = found.keys().copied().collect();
    names.sort_by_key(|n| (*n != "origin", *n));
    let mut out: Vec<String> = Vec::new();
    for remote in names.iter().flat_map(|n| &found[n]) {
        if !out.contains(remote) {
            out.push(remote.clone());
        }
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::normalize_remote;

    #[test]
    fn remotes_reduce_to_host_and_path() {
        for (url, want) in [
            (
                "https://github.com/Owner/Repo.git",
                Some("github.com/owner/repo"),
            ),
            (
                "https://user:tok@github.com:8443/o/r/",
                Some("github.com/o/r"),
            ),
            (
                "git@github.com:Owner/Repo.git",
                Some("github.com/owner/repo"),
            ),
            (
                "ssh://git@example.org/team/sub/repo",
                Some("example.org/team/sub/repo"),
            ),
            ("git+ssh://example.org:22/a/b", Some("example.org/a/b")),
            ("example.org:a/b", Some("example.org/a/b")),
            ("localhost:a/b", Some("localhost/a/b")),
            ("  https://example.org/a/b  ", Some("example.org/a/b")),
            ("file:///srv/repo.git", None),
            ("/srv/repo.git", None),
            ("../repo", None),
            ("c:/repo", None),
            ("https://example.org", None),
            ("https://example.org/a/../b", None),
            ("https://example.org/a b/c", None),
            ("https://nodots/a/b", None),
            ("host:", None),
            ("host://x/y", None),
            ("", None),
        ] {
            assert_eq!(normalize_remote(url).as_deref(), want, "{url}");
        }
    }
}
