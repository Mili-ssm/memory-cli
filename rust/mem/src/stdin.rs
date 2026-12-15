//! Standard input for the commands that read it before they decide (owner decision 2026-12-08).
//!
//! `read_all` takes the whole input once and keeps it: when the command then defers, `main` hands the same bytes to
//! `mem-py` (`fallback::run`), because nothing else can read them again. The kept bytes are a process-wide cell, the
//! one hidden state of this module, because every command shares the `fn(&[OsString]) -> Option<i32>` shape.
//! `python_text` is `sys.stdin.read()` of `common._read_body`: it answers only when Python would decode the bytes the
//! same way, and `None` makes the caller defer.

use mem_core::config::Env;
use mem_core::platform::WINDOWS;
use std::io::{IsTerminal, Read};
use std::sync::OnceLock;

const BOM: char = '\u{feff}';
static KEPT: OnceLock<Vec<u8>> = OnceLock::new();

/// All of standard input, read once; `None` for a terminal (Python refuses it) or an input that cannot be read.
pub(crate) fn read_all() -> Option<&'static [u8]> {
    if let Some(kept) = KEPT.get() {
        return Some(kept);
    }
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let mut bytes = Vec::new();
    // A mid-stream read error forwards nothing read so far: the child then reads whatever is left of the stream.
    stdin.read_to_end(&mut bytes).ok()?;
    Some(KEPT.get_or_init(|| bytes))
}

/// Keeps `bytes` already read (by a reader with its own deadline) for the process that takes over from this one.
///
/// Called at most once per process, and never after `read_all` kept its own read: the bytes already kept win.
pub(crate) fn keep(bytes: Vec<u8>) {
    let fresh = KEPT.set(bytes).is_ok();
    debug_assert!(fresh, "standard input was already kept");
}

/// The input `read_all` took, for the process that takes over from this one.
pub(crate) fn kept() -> Option<&'static [u8]> {
    KEPT.get().map(Vec::as_slice)
}

/// Whether Python's standard input decodes UTF-8: `PYTHONIOENCODING` naming UTF-8, or unset and either UTF-8 mode on, or (outside
/// Windows, where the default is the ANSI code page) a UTF-8 locale. A `C` locale or no locale is not vouched for.
fn decodes_utf8(env: &Env) -> bool {
    if let Some(named) = env.get("PYTHONIOENCODING") {
        return names_utf8(named);
    }
    if let Some(mode) = env.get("PYTHONUTF8") {
        return mode == "1";
    }
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| env.get(name).filter(|value| !value.is_empty()))
        .unwrap_or("")
        .to_ascii_lowercase();
    !WINDOWS && (locale.contains("utf-8") || locale.contains("utf8"))
}

/// Whether a `PYTHONIOENCODING` value (`name[:errors]`) names UTF-8 itself; any other codec (utf-16, cp037, ...) reads
/// even ASCII bytes differently.
fn names_utf8(value: &str) -> bool {
    let name = value.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(name.as_str(), "utf-8" | "utf8" | "utf_8")
}

/// The bytes as `sys.stdin.read()` decodes them: `None` when they are not UTF-8 or Python would decode them another way.
fn vouched_text<'a>(bytes: &'a [u8], env: &Env) -> Option<&'a str> {
    let text = std::str::from_utf8(bytes).ok()?;
    if env
        .get("PYTHONIOENCODING")
        .is_some_and(|named| !names_utf8(named))
    {
        return None;
    }
    (text.is_ascii() || decodes_utf8(env)).then_some(text)
}

/// `sys.stdin.read().removeprefix("﻿").replace("\r\n", "\n")`; `None` when the bytes are not UTF-8, when
/// Python would decode them another way, or when it would read a lone CR differently (text mode on Windows).
pub(crate) fn python_text(bytes: &[u8], env: &Env) -> Option<String> {
    let text = vouched_text(bytes, env)?;
    let text = text.strip_prefix(BOM).unwrap_or(text).replace("\r\n", "\n");
    (!(WINDOWS && text.contains('\r'))).then_some(text)
}

/// `sys.stdin.read()` as it is: a byte order mark stays a character and a CR LF stays two; `None` as `python_text`
/// (and on Windows, whose text mode turns every CR into a line end).
pub(crate) fn stream_text(bytes: &[u8], env: &Env) -> Option<String> {
    let text = vouched_text(bytes, env)?;
    (!(WINDOWS && text.contains('\r'))).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::python_text;
    use mem_core::config::Env;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn ascii_is_read_as_python_reads_it() {
        let text = python_text(b"\xef\xbb\xbfa\r\nb\n", &env(&[("PYTHONUTF8", "1")]));
        assert_eq!(text.as_deref(), Some("a\nb\n"));
        let text = python_text(b"a\r\rb\r\n", &env(&[]));
        let expected = (!cfg!(windows)).then_some("a\r\rb\n");
        assert_eq!(text.as_deref(), expected);
    }

    #[test]
    fn a_bom_is_removed_once() {
        let text = python_text("\u{feff}\u{feff}x".as_bytes(), &env(&[("PYTHONUTF8", "1")]));
        assert_eq!(text.as_deref(), Some("\u{feff}x"));
    }

    #[test]
    fn bytes_that_are_not_utf8_are_not_vouched_for() {
        assert_eq!(python_text(b"a\xffb", &env(&[("PYTHONUTF8", "1")])), None);
    }

    #[test]
    fn non_ascii_needs_a_utf8_input_encoding() {
        let bytes = "é\n".as_bytes();
        for (pairs, ok) in [
            (vec![], false),
            (vec![("LANG", "C")], false),
            (vec![("LANG", "es_ES.ISO-8859-1")], false),
            (vec![("LC_ALL", "C"), ("LANG", "en_US.UTF-8")], false),
            (vec![("PYTHONUTF8", "0"), ("LANG", "en_US.UTF-8")], false),
            (vec![("PYTHONUTF8", "1")], true),
            (
                vec![("PYTHONUTF8", "1"), ("PYTHONIOENCODING", "latin-1")],
                false,
            ),
            (vec![("PYTHONIOENCODING", "utf-8")], true),
            (vec![("LANG", "C.UTF-8")], !cfg!(windows)),
            (vec![("LC_ALL", "en_US.utf8")], !cfg!(windows)),
        ] {
            assert_eq!(python_text(bytes, &env(&pairs)).is_some(), ok, "{pairs:?}");
        }
    }

    #[test]
    fn another_input_codec_reads_even_ascii_differently() {
        for (name, ok) in [
            ("utf-16", false),
            ("cp037", false),
            ("ascii", false),
            ("UTF-8", true),
            ("utf8:replace", true),
        ] {
            let pairs = [("PYTHONIOENCODING", name)];
            assert_eq!(python_text(b"a\n", &env(&pairs)).is_some(), ok, "{name}");
        }
    }
}
