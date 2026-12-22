//! `research/web.py` `fetch_raw`: the redirect loop of `fetch-sources`, over the guard, a [`Resolver`] and a
//! [`Connector`] it is handed (the real ones are `platform::resolver::SystemResolver` and [`connect::Direct`]).
//!
//! One hop is: the deadline check (before anything is resolved), the guard (`checked_address` with the real hop
//! number, so `allow_hosts` counts on hop 0 only), one [`http::get`] over a fresh connection, then the status decides: 301, 302, 303, 307 and 308
//! name the next URL in `Location`, any other status but 200 is `HTTP <status>`, and 200 ends with the body and its
//! `Content-Type`. At most `max_redirects + 1` requests are made.
//!
//! - The `Location` is read as `http.client` does (latin-1); a non-ASCII one, or a response with more than one
//!   `Location` header (Python would join them with `, `), is refused. A missing or empty one fails the fetch as in
//!   Python. The next URL is `url::join(previous URL text, Location)`; a join that fails refuses the fetch.
//! - A redirect from `https` to `http` is followed, as Python follows any http(s) target the guard accepts: the
//!   transport is not what keeps a page private, the address guard is.
//! - The sandbox is a parameter ([`Options::sandboxed`]): `net` sits below `config`, so the caller reads
//!   `MEM_SANDBOX` (`platform::sandbox::active`) and passes it; the refusal comes before anything else.
//! - The clock is read here (one `Instant::now()` at the start and one per check); a test uses a connector that
//!   spends time. Only `Accept` and `User-Agent` can be set (`fetch-sources` sets those two and nothing else).

use std::cell::RefCell;
use std::fmt;
use std::time::{Duration, Instant};

use super::connect::Connector;
use super::guard::{GuardError, checked_address};
use super::http::{self, DEFAULT_ACCEPT, DEFAULT_USER_AGENT};
use super::resolver::Resolver;
use super::url;

pub use super::http::Over;

/// Python's `fetch_raw` defaults.
pub const MAX_REDIRECTS: usize = 3;
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const TOTAL_DEADLINE: Duration = Duration::from_secs(20);

const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];

/// A fetch that did not produce a page. The text is Python's message where Python has one.
#[derive(Debug, PartialEq, Eq)]
pub enum FetchError {
    /// `FetchRefusedError`: the URL, the address, the sandbox or a redirect is not allowed.
    Refused(String),
    /// `FetchFailedError`: the network or the server failed.
    Failed(String),
    /// What `limit_for` refused a content type with (Python lets that exception pass untouched).
    Limit(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Refused(text) | Self::Failed(text) | Self::Limit(text)) = self;
        f.write_str(text)
    }
}

impl From<GuardError> for FetchError {
    fn from(error: GuardError) -> Self {
        match error {
            GuardError::Refused(text) => Self::Refused(text),
            GuardError::Failed(text) => Self::Failed(text),
        }
    }
}

fn refused(text: &str) -> FetchError {
    FetchError::Refused(text.to_owned())
}

fn failed(text: &str) -> FetchError {
    FetchError::Failed(text.to_owned())
}

/// `FetchOptions` of Python, with its defaults in [`Default`].
pub struct Options<'a> {
    /// `MEM_SANDBOX=1`: refuse before anything else.
    pub sandboxed: bool,
    pub over: Over,
    /// The whole call, every hop together.
    pub deadline: Duration,
    pub max_redirects: usize,
    /// Hosts (any case) that skip the address check, on the first hop only.
    pub allow_hosts: &'a [String],
    /// The ports that may be fetched, checked on every hop (the port the guard reads, so a tab or a newline inside
    /// the URL changes nothing) except the first hop of an `allow_hosts` host, which any port serves; `None` allows
    /// any port, as `fetch-sources` always has.
    pub ports: Option<&'a [u16]>,
    /// Per socket operation.
    pub timeout: Duration,
    pub accept: &'a str,
    pub user_agent: &'a str,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            sandboxed: false,
            over: Over::Truncate,
            deadline: TOTAL_DEADLINE,
            max_redirects: MAX_REDIRECTS,
            allow_hosts: &[],
            ports: None,
            timeout: TIMEOUT,
            accept: DEFAULT_ACCEPT,
            user_agent: DEFAULT_USER_AGENT,
        }
    }
}

/// What a hop came to.
enum Hop {
    Page(Vec<u8>, String),
    Redirect(String),
}

/// The `Location` of a redirect as text: one header, ASCII, not empty.
fn location(response: &http::Response) -> Result<String, FetchError> {
    let count = response
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("location"))
        .count();
    if count > 1 {
        return Err(refused("redirect with more than one location"));
    }
    match response.header("location") {
        Some(target) if !target.is_empty() => {
            if target.is_ascii() {
                Ok(target)
            } else {
                Err(refused("redirect location is not ASCII"))
            }
        }
        _ => Err(FetchError::Failed(format!(
            "redirect without a location ({})",
            response.status
        ))),
    }
}

/// `fetch_raw(url, limit_for, **options)`: `(body, Content-Type lowercased, parameters kept)` of a page.
///
/// `limit_for(content type)` gives the byte limit (lowercase type, parameters cut); its error text refuses the type.
/// Past the limit, [`Over::Truncate`] cuts the body and [`Over::Fail`] fails. No proxy variable is read anywhere.
///
/// # Errors
///
/// [`FetchError`]; see its variants.
pub fn fetch_raw(
    url: &str,
    limit_for: &dyn Fn(&str) -> Result<usize, String>,
    options: &Options,
    resolver: &dyn Resolver,
    connector: &dyn Connector,
) -> Result<(Vec<u8>, String), FetchError> {
    if options.sandboxed {
        return Err(refused("network access is off in this session"));
    }
    let end = Instant::now()
        .checked_add(options.deadline)
        .ok_or_else(|| refused("total time limit is too large"))?;
    let allowed: Vec<String> = options
        .allow_hosts
        .iter()
        .map(|host| host.to_lowercase())
        .collect();
    let mut url = url.to_owned();
    let mut hop = 0;
    loop {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(failed("total time limit passed"));
        }
        let checked = checked_address(&url, hop, &allowed, resolver)?;
        // a host the owner names is fetched on any port, on the first hop only (as it skips the address check)
        let named = hop == 0 && allowed.iter().any(|host| host == checked.host());
        if !named
            && options
                .ports
                .is_some_and(|ports| !ports.contains(&checked.port()))
        {
            return Err(refused("port not allowed"));
        }
        let refusal = RefCell::new(None);
        let limit = |content_type: &str| {
            limit_for(content_type).inspect_err(|text| *refusal.borrow_mut() = Some(text.clone()))
        };
        let request = http::Options {
            accept: options.accept,
            user_agent: options.user_agent,
            timeout: options.timeout.min(remaining),
            over: options.over,
            limit_for: &limit,
        };
        let response = http::get(connector, &checked, &request, end).map_err(|error| {
            if let Some(text) = refusal.take() {
                FetchError::Limit(text)
            } else if Instant::now() >= end {
                failed("total time limit passed")
            } else {
                FetchError::Failed(error.to_string())
            }
        })?;
        let got = if REDIRECTS.contains(&response.status) {
            Hop::Redirect(location(&response)?)
        } else if response.status == 200 {
            let content_type = response.header("content-type").unwrap_or_default();
            Hop::Page(response.body, content_type.to_lowercase())
        } else {
            return Err(FetchError::Failed(format!("HTTP {}", response.status)));
        };
        match got {
            Hop::Page(body, content_type) => return Ok((body, content_type)),
            Hop::Redirect(_) if hop == options.max_redirects => {
                return Err(refused("too many redirects"));
            }
            Hop::Redirect(target) => {
                url = url::join(&url, &target)
                    .map_err(|e| FetchError::Refused(format!("invalid URL: {e}")))?;
                hop += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests;
