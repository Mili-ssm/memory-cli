//! `secret_in`: the name of the first secret pattern found in any text, or in all of them joined.
//!
//! The regex crate here has no Unicode tables (and no look-behind), so what Python's `re` does for str patterns is
//! spelled out: `\s` is [`space!`], `\S` its negation, and `(?i)` on the keywords of the assignment pattern is a
//! class per letter. Python's `IGNORECASE` also matches `ſ` (U+017F) for `s`, `ı` and `İ` (U+0131, U+0130) for `i`
//! and the Kelvin sign (U+212A) for `k`; no other non-ASCII character folds onto a letter of the keywords or of the
//! placeholders (`tests/parity/test_scan.py` checks that against every code point). `\b` after a keyword is left
//! out: the pattern goes on with a quote, a space, `:` or `=`, none of them a word character, so it always holds.

use regex::Regex;
use std::sync::LazyLock;

/// Python's `\s` (Unicode white space and the ASCII separators U+001C to U+001F), spelled out for a character class.
macro_rules! space {
    () => {
        r"\t\n\x0b\x0c\r \x1c-\x1f\x{85}\x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}"
    };
}

/// A pattern that `Regex::new` accepts: a literal of this file.
fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("the secret pattern is valid")
}

/// The patterns of `SECRET_PATTERNS` that need no look-behind, in Python's order, after the private key and AWS ones
/// and before the API key one (which is [`api_key_in`]).
static PRIVATE_KEY: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"));
static AWS: LazyLock<Regex> = LazyLock::new(|| pattern(r"AKIA[0-9A-Z]{16}"));
static GITHUB: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{20,}"));
static SLACK: LazyLock<Regex> =
    LazyLock::new(|| pattern(concat!(r"xox[bpars]-[^", space!(), r"]{10,}")));
static URL_CREDENTIAL: LazyLock<Regex> =
    LazyLock::new(|| pattern(concat!(r"://[^/", space!(), r":@]+:[^/", space!(), r"@]+@")));

/// One letter of a keyword as a class: itself in both cases and what Python's `IGNORECASE` folds onto it.
fn letter(c: char) -> String {
    let extra = match c {
        's' => r"\x{17f}",
        'i' => r"\x{131}\x{130}",
        'k' => r"\x{212a}",
        _ => "",
    };
    format!("[{}{}{extra}]", c, c.to_ascii_uppercase())
}

fn word(text: &str) -> String {
    text.chars().map(letter).collect()
}

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"(?:{}|{}|{}|{}[_-]?{}|{})["']?[{sp}]*[:=][{sp}]*["']?([^{sp}]{{8,}})"#,
        word("password"),
        word("passwd"),
        word("secret"),
        word("api"),
        word("key"),
        word("token"),
        sp = space!(),
    ))
});

/// `_PLACEHOLDER`: a value that is a template (`<...>`, an ellipsis, `xxx`, `changeme`, `example`), optionally quoted.
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"\A["']?(?:<[^>]*>|\x{{2026}}|\.\.\.|[xX]{{3,}}|{}|{})"#,
        word("changeme"),
        word("example"),
    ))
});

/// The API key pattern `(?<![A-Za-z0-9])sk-[A-Za-z0-9_-]{20,}`: every `sk-` not right after an ASCII letter or digit,
/// followed by 20 or more of `[A-Za-z0-9_-]` (a hand-written look-behind; a consumed match must not hide a later `sk-`).
fn api_key_in(text: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices("sk-").any(|(at, _)| {
        let after = at + 3;
        let preceded = at > 0 && bytes[at - 1].is_ascii_alphanumeric();
        let run = bytes[after..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'-')
            .take(20)
            .count();
        !preceded && run == 20
    })
}

/// `_ASSIGNMENT` over `finditer`: a match whose value is not a placeholder. A placeholder match still consumes its
/// value, so a key inside it is not looked at, as in Python.
fn assignment_in(text: &str) -> bool {
    ASSIGNMENT
        .captures_iter(text)
        .any(|found| !PLACEHOLDER.is_match(&found[1]))
}

fn name_in(text: &str) -> Option<&'static str> {
    let patterns: [(&str, bool); 6] = [
        ("private key", PRIVATE_KEY.is_match(text)),
        ("AWS access key id", AWS.is_match(text)),
        ("GitHub token", GITHUB.is_match(text)),
        ("API key", api_key_in(text)),
        ("Slack token", SLACK.is_match(text)),
        ("credential in a URL", URL_CREDENTIAL.is_match(text)),
    ];
    patterns
        .iter()
        .find(|(_, hit)| *hit)
        .map(|(name, _)| *name)
        .or_else(|| assignment_in(text).then_some("secret assignment"))
}

/// Name of the first secret pattern found in any text, or `None`. The texts are checked one by one and joined with
/// a line feed, as Python does (a key and its value may sit in two texts).
#[must_use]
pub fn secret_in(texts: &[&str]) -> Option<&'static str> {
    let joined = texts.join("\n");
    texts
        .iter()
        .copied()
        .chain(std::iter::once(joined.as_str()))
        .find_map(name_in)
}
