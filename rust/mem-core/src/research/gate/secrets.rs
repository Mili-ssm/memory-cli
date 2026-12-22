//! Secret shapes that only the web gate looks for, on top of `memories::scan::secret_in` (which `mem remember` keeps
//! as it is): what leaves the machine is checked harder than what is written to a store.

use crate::memories::scan::secret_in;
use regex::Regex;
use std::sync::LazyLock;

/// A pattern that `Regex::new` accepts: a literal of this file.
fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("the secret pattern is valid")
}

/// Three base64url parts, the first a JSON header (`eyJ`).
static JWT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{2,}\.[A-Za-z0-9_-]{2,}"));
static GOOGLE_KEY: LazyLock<Regex> = LazyLock::new(|| pattern(r"AIza[0-9A-Za-z_-]{35}"));
static GITLAB: LazyLock<Regex> = LazyLock::new(|| pattern(r"glpat-[0-9A-Za-z_-]{20,}"));
static AWS_SESSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"ASIA[0-9A-Z]{16}"));
/// `Bearer` (any case) and a value of 16 characters or more; it is a secret only with a digit in it or a capital
/// inside a word (`Bearer authentication-header-field` is prose).
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[Bb][Ee][Aa][Rr][Ee][Rr][ \t\r\n]+([A-Za-z0-9._~+/=-]{16,})"));

/// A lower-case letter followed by a capital: `abcDef`, as a token mixes cases and prose does not.
fn camel(value: &str) -> bool {
    value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            word.as_bytes()
                .windows(2)
                .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase())
        })
}

fn bearer(text: &str) -> bool {
    BEARER
        .captures_iter(text)
        .any(|found| found[1].bytes().any(|b| b.is_ascii_digit()) || camel(&found[1]))
}

/// The name of the first secret found in `text`: the patterns of `mem remember` first, then the web-only ones.
pub(super) fn egress_secret(text: &str) -> Option<&'static str> {
    secret_in(&[text]).or_else(|| {
        [
            ("JWT", &*JWT),
            ("Google API key", &*GOOGLE_KEY),
            ("GitLab token", &*GITLAB),
            ("AWS session key id", &*AWS_SESSION),
        ]
        .into_iter()
        .find(|(_, pattern)| pattern.is_match(text))
        .map(|(name, _)| name)
        .or_else(|| bearer(text).then_some("bearer token"))
    })
}
