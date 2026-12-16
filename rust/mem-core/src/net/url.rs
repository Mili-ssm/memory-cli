//! `urllib.parse.urlsplit`, `urlparse` (the params split) and `urljoin` as `CPython` 3.12 runs them, for everything the
//! address guard and the redirect follower depend on.
//!
//! Where Python raises `ValueError` (an unbalanced or malformed bracket, an IPv4 address in brackets) the split fails.
//! A non-ASCII authority fails too: Python accepts the ones that survive NFKC and then resolves them through IDNA,
//! which the port does not do, so refusing them is the safe side.
//!
//! `urljoin` follows 3.12. `CPython` 3.15 differs (it keeps an empty query and a fragment of the base, `urljoin(base,
//! "?")`, and no longer splits `;params`); the shared corpus test records those rows. A redirect target is checked by
//! the guard afterwards, so a difference there never decides which host is fetched without the check.

use std::fmt;

use super::ip;

/// Why a URL could not be split.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum UrlError {
    /// Python's "Invalid IPv6 URL" and the bracketed-host checks of 3.12.
    Brackets,
    /// The authority holds a non-ASCII character.
    NonAsciiAuthority,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Brackets => f.write_str("invalid bracketed host"),
            Self::NonAsciiAuthority => f.write_str("non-ASCII host"),
        }
    }
}

/// The five parts of `urlsplit`.
#[derive(Debug, PartialEq, Eq, Clone, Default)]
pub struct Split {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

/// What `SplitResult.hostname`, `.port` and the userinfo properties read out of the netloc.
#[derive(Debug, PartialEq, Eq)]
pub struct HostInfo<'a> {
    /// Lowercased, brackets removed, a `%zone` kept as written; empty where Python's `hostname` is `None`.
    pub hostname: String,
    /// The host was written in brackets.
    pub bracketed: bool,
    /// The text after the host's `:`; `None` where Python's is empty.
    pub port: Option<&'a str>,
    /// The netloc holds an `@`: `username` is not `None`.
    pub userinfo: bool,
}

/// Characters of a scheme name.
fn scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// The text before the first of `/`, `?`, `#` at or after `start`, and the rest.
fn split_netloc(url: &str, start: usize) -> (&str, &str) {
    let delim = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |at| start + at);
    (&url[start..delim], &url[delim..])
}

/// The part of a netloc that follows the last `@`.
fn host_part(netloc: &str) -> &str {
    netloc.rsplit_once('@').map_or(netloc, |(_, rest)| rest)
}

/// `(hostname, port)` as `_hostinfo` cuts them, without lowercasing.
fn host_and_port(netloc: &str) -> (&str, &str) {
    let hostinfo = host_part(netloc);
    if let Some((_, bracketed)) = hostinfo.split_once('[') {
        let (host, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        (host, after.split_once(':').map_or("", |(_, port)| port))
    } else {
        hostinfo.split_once(':').unwrap_or((hostinfo, ""))
    }
}

/// `_check_bracketed_host`: an `IPvFuture` literal or an IPv6 address (with an optional `%zone`).
fn bracketed_host_is_valid(host: &str) -> bool {
    if let Some(rest) = host.strip_prefix('v') {
        let digits = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        return digits > 0
            && rest[digits..]
                .strip_prefix('.')
                .is_some_and(|tail| !tail.is_empty());
    }
    let address = match host.split_once('%') {
        Some((_, zone)) if zone.is_empty() || zone.contains('%') => return false,
        Some((address, _)) => address,
        None => host,
    };
    // an IPv4 address in brackets is refused: `parse_v6` demands colons
    ip::parse_v6(address).is_some()
}

/// `_check_bracketed_netloc`, run when the netloc holds both a `[` and a `]`.
fn check_bracketed_netloc(netloc: &str) -> Result<(), UrlError> {
    let hostinfo = host_part(netloc);
    let host = if let Some((before, bracketed)) = hostinfo.split_once('[') {
        if !before.is_empty() {
            return Err(UrlError::Brackets);
        }
        let (host, after) = bracketed.split_once(']').unwrap_or((bracketed, ""));
        if !after.is_empty() && !after.starts_with(':') {
            return Err(UrlError::Brackets);
        }
        host
    } else {
        hostinfo.split_once(':').map_or(hostinfo, |(host, _)| host)
    };
    if bracketed_host_is_valid(host) {
        Ok(())
    } else {
        Err(UrlError::Brackets)
    }
}

/// `urlsplit(url, default_scheme)`.
///
/// # Errors
///
/// Where Python raises `ValueError`, and for a non-ASCII authority.
pub fn split(url: &str, default_scheme: &str) -> Result<Split, UrlError> {
    let cleaned: String = url
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = cleaned.as_str();
    let mut scheme = default_scheme.to_owned();
    if let Some(colon) = rest.find(':')
        && colon > 0
        && rest.starts_with(|c: char| c.is_ascii_alphabetic())
        && rest[..colon].chars().all(scheme_char)
    {
        scheme = rest[..colon].to_ascii_lowercase();
        rest = &rest[colon + 1..];
    }
    let mut netloc = "";
    if rest.starts_with("//") {
        (netloc, rest) = split_netloc(rest, 2);
        let (open, close) = (netloc.contains('['), netloc.contains(']'));
        if open != close {
            return Err(UrlError::Brackets);
        }
        if open {
            check_bracketed_netloc(netloc)?;
        }
    }
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    if !netloc.is_ascii() {
        return Err(UrlError::NonAsciiAuthority);
    }
    Ok(Split {
        scheme,
        netloc: netloc.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        fragment: fragment.to_owned(),
    })
}

impl Split {
    /// `hostname`, `port` text and userinfo presence of the netloc.
    #[must_use]
    pub fn host_info(&self) -> HostInfo<'_> {
        let (host, port) = host_and_port(&self.netloc);
        // a zone id keeps its case
        let (address, zone) = host.split_at(host.find('%').unwrap_or(host.len()));
        HostInfo {
            hostname: format!("{}{zone}", address.to_ascii_lowercase()),
            bracketed: host_part(&self.netloc).contains('['),
            port: (!port.is_empty()).then_some(port),
            userinfo: self.netloc.contains('@'),
        }
    }
}

/// `SplitResult.port` as a number: ASCII digits, at most 65535 (leading zeros allowed). `None` where Python raises
/// `ValueError`.
#[must_use]
pub fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = text.trim_start_matches('0');
    if digits.len() > 5 {
        return None;
    }
    if digits.is_empty() {
        return Some(0);
    }
    digits.parse().ok()
}

const USES_RELATIVE: &[&str] = &[
    "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
    "prospero", "rtsp", "rtsps", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
];

const USES_NETLOC: &[&str] = &[
    "",
    "ftp",
    "http",
    "gopher",
    "nntp",
    "telnet",
    "imap",
    "wais",
    "file",
    "mms",
    "https",
    "shttp",
    "snews",
    "prospero",
    "rtsp",
    "rtsps",
    "rtspu",
    "rsync",
    "svn",
    "svn+ssh",
    "sftp",
    "nfs",
    "git",
    "git+ssh",
    "ws",
    "wss",
    "itms-services",
];

const USES_PARAMS: &[&str] = &[
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu",
    "sip", "sips", "mms", "sftp", "tel",
];

/// The six parts of `urlparse`.
struct Parsed {
    split: Split,
    params: String,
}

/// `urlparse(url, default_scheme)`: `urlsplit`, then the `;params` of the last path segment.
fn parse(url: &str, default_scheme: &str) -> Result<Parsed, UrlError> {
    let mut split = split(url, default_scheme)?;
    let mut params = String::new();
    if USES_PARAMS.contains(&split.scheme.as_str()) && split.path.contains(';') {
        let from = split.path.rfind('/').unwrap_or(0);
        if let Some(at) = split.path[from..].find(';').map(|at| from + at) {
            split.path[at + 1..].clone_into(&mut params);
            split.path.truncate(at);
        }
    }
    Ok(Parsed { split, params })
}

/// `urlunparse`.
fn unparse(parts: &Parsed) -> String {
    let Split {
        scheme,
        netloc,
        path,
        query,
        fragment,
    } = &parts.split;
    let mut url = path.clone();
    if !parts.params.is_empty() {
        url = format!("{url};{}", parts.params);
    }
    if !netloc.is_empty() {
        if !url.is_empty() && !url.starts_with('/') {
            url.insert(0, '/');
        }
        url = format!("//{netloc}{url}");
    } else if url.starts_with("//")
        || (!scheme.is_empty()
            && USES_NETLOC.contains(&scheme.as_str())
            && (url.is_empty() || url.starts_with('/')))
    {
        url = format!("//{url}");
    }
    if !scheme.is_empty() {
        url = format!("{scheme}:{url}");
    }
    if !query.is_empty() {
        url = format!("{url}?{query}");
    }
    if !fragment.is_empty() {
        url = format!("{url}#{fragment}");
    }
    url
}

/// The path of `base` joined with a relative `path` (RFC 3986 dot segments, as `urljoin` resolves them).
fn resolve_path(base_path: &str, path: &str) -> String {
    let mut base_parts: Vec<&str> = base_path.split('/').collect();
    if base_parts.last() != Some(&"") {
        base_parts.pop();
    }
    let segments: Vec<&str> = if path.starts_with('/') {
        path.split('/').collect()
    } else {
        let all: Vec<&str> = base_parts.into_iter().chain(path.split('/')).collect();
        let last = all.len() - 1;
        // empty segments inside the path would only add redundant slashes
        all.iter()
            .enumerate()
            .filter(|(at, seg)| *at == 0 || *at == last || !seg.is_empty())
            .map(|(_, seg)| *seg)
            .collect()
    };
    let mut resolved: Vec<&str> = Vec::new();
    for seg in &segments {
        match *seg {
            ".." => {
                resolved.pop();
            }
            "." => {}
            other => resolved.push(other),
        }
    }
    if segments
        .last()
        .is_some_and(|seg| matches!(*seg, "." | ".."))
    {
        resolved.push("");
    }
    let joined = resolved.join("/");
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// `urljoin(base, url)`.
///
/// # Errors
///
/// Where either URL fails to split (Python raises `ValueError`, or the authority is not ASCII).
pub fn join(base: &str, url: &str) -> Result<String, UrlError> {
    if base.is_empty() {
        return Ok(url.to_owned());
    }
    if url.is_empty() {
        return Ok(base.to_owned());
    }
    let b = parse(base, "")?;
    let mut u = parse(url, &b.split.scheme)?;
    let scheme = u.split.scheme.as_str();
    if scheme != b.split.scheme || !USES_RELATIVE.contains(&scheme) {
        return Ok(url.to_owned());
    }
    if USES_NETLOC.contains(&scheme) {
        if !u.split.netloc.is_empty() {
            return Ok(unparse(&u));
        }
        u.split.netloc.clone_from(&b.split.netloc);
    }
    if u.split.path.is_empty() && u.params.is_empty() {
        u.split.path.clone_from(&b.split.path);
        u.params.clone_from(&b.params);
        if u.split.query.is_empty() {
            u.split.query.clone_from(&b.split.query);
        }
        return Ok(unparse(&u));
    }
    u.split.path = resolve_path(&b.split.path, &u.split.path);
    Ok(unparse(&u))
}

#[cfg(test)]
mod tests;
