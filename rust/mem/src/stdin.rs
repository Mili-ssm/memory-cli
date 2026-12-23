//! Standard input for the commands that read it before they decide (owner decision 2026-12-08).
//!
//! `read_all` takes the whole input once and keeps it: when the command then defers, `main` hands the same bytes to
//! `mem-py` (`fallback::run`), because nothing else can read them again. The kept bytes are a process-wide cell, the
//! one hidden state of this module, because every command shares the `fn(&[OsString]) -> Option<i32>` shape.
//! `python_text` is `sys.stdin.read()` of `common._read_body`: it answers only when Python would decode the bytes the
//! same way, and `None` makes the caller defer.

use mem_core::config::Env;
use mem_core::platform::WINDOWS;
use std::fmt::Write as _;
use std::io::{IsTerminal, Read};
use std::sync::OnceLock;

const BOM: char = '\u{feff}';
static KEPT: OnceLock<Vec<u8>> = OnceLock::new();
static NOT_TEXT: OnceLock<()> = OnceLock::new();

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

/// The text of a body on standard input: UTF-8, without a byte order mark, with LF line ends; `None` when it cannot
/// be read or is not UTF-8, which [`refused_body`] then reports. The locale does not change the reading: a store is
/// UTF-8.
pub(crate) fn body() -> Option<String> {
    let text = std::str::from_utf8(read_all()?).ok();
    if text.is_none() {
        let _ = NOT_TEXT.set(());
    }
    let text = text?;
    Some(native_lines(text.strip_prefix(BOM).unwrap_or(text)).replace("\r\n", "\n"))
}

/// What Python's text mode does to the line ends: on Windows every CR LF and lone CR reads as LF.
pub(crate) fn native_lines(text: &str) -> String {
    if WINDOWS {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    }
}

/// Whether [`body`] found bytes that are not UTF-8.
pub(crate) fn refused_body() -> bool {
    NOT_TEXT.get().is_some()
}

/// The input `read_all` took, for the process that takes over from this one.
pub(crate) fn kept() -> Option<&'static [u8]> {
    KEPT.get().map(Vec::as_slice)
}

/// The locale name Python's `LC_CTYPE` follows (`LC_ALL`, then `LC_CTYPE`, then `LANG`), lower case; empty when none is set.
fn locale_name(env: &Env) -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| env.get(name).filter(|value| !value.is_empty()))
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Whether Python runs in UTF-8 mode without `PYTHONIOENCODING` deciding: `PYTHONUTF8=1`, or (outside Windows) the
/// variable unset and the `C` or `POSIX` locale, which switch the mode on by themselves.
fn utf8_mode(env: &Env) -> bool {
    match env.get("PYTHONUTF8") {
        Some(mode) => mode == "1",
        None => !WINDOWS && matches!(locale_name(env).as_str(), "" | "c" | "posix"),
    }
}

/// Whether Python's standard input decodes UTF-8: `PYTHONIOENCODING` naming UTF-8, or unset and either UTF-8 mode on, or (outside
/// Windows, where the default is the ANSI code page) a UTF-8 locale. A `C` locale with UTF-8 mode off decodes ASCII.
fn decodes_utf8(env: &Env) -> bool {
    if let Some(named) = env.get("PYTHONIOENCODING") {
        return names_utf8(named);
    }
    if utf8_mode(env) {
        return true;
    }
    if env.get("PYTHONUTF8").is_some() {
        return false;
    }
    let locale = locale_name(env);
    !WINDOWS && (locale.contains("utf-8") || locale.contains("utf8"))
}

/// What `sys.stdin` and `sys.stdout` do with a byte or a character that is not UTF-8 text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Errors {
    /// `strict`: reading raises `UnicodeDecodeError`, printing a lone surrogate `UnicodeEncodeError`.
    Strict,
    /// `surrogateescape`: an undecodable byte reads as the lone surrogate U+DC80..=U+DCFF and prints as that byte.
    Escape,
}

/// The error handler of Python's standard streams, for the environments where it is known: `PYTHONIOENCODING` with
/// UTF-8 and no, `strict` or `surrogateescape` handler, UTF-8 mode (which makes it `surrogateescape`). `None` for the
/// rest (another codec or handler; a UTF-8 locale beside UTF-8 mode off, where the handler depends on whether the
/// locale is installed).
pub(crate) fn errors(env: &Env) -> Option<Errors> {
    if let Some(named) = env.get("PYTHONIOENCODING") {
        return match named.split_once(':').map_or("", |(_, handler)| handler) {
            "" | "strict" if names_utf8(named) => Some(Errors::Strict),
            "surrogateescape" if names_utf8(named) => Some(Errors::Escape),
            _ => None,
        };
    }
    utf8_mode(env).then_some(Errors::Escape)
}

/// Whether a text Python prints reaches the output as UTF-8: the same environment that decides how it reads.
pub(crate) fn prints_utf8(env: &Env) -> bool {
    decodes_utf8(env)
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

/// What `sys.stdin.read()` holds when the bytes may not be UTF-8.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Held {
    Text(String),
    /// Python's `strict` handler raises `UnicodeDecodeError`: the read fails.
    Undecodable,
    /// `surrogateescape`: the text as code points, each undecodable byte its lone surrogate U+DC80..=U+DCFF.
    Escaped(Vec<u32>),
}

/// [`stream_text`] that also answers for bytes that are not UTF-8, as the stream's error handler does ([`errors`]);
/// `None` when this port cannot vouch for what Python reads.
pub(crate) fn stream_held(bytes: &[u8], env: &Env) -> Option<Held> {
    if std::str::from_utf8(bytes).is_ok() {
        return stream_text(bytes, env).map(Held::Text);
    }
    if WINDOWS || !decodes_utf8(env) {
        return None;
    }
    match errors(env)? {
        Errors::Strict => Some(Held::Undecodable),
        Errors::Escape => Some(Held::Escaped(escaped_points(bytes))),
    }
}

/// The code points of `bytes` decoded as UTF-8 with `surrogateescape`: every byte of an undecodable sequence is
/// escaped on its own.
fn escaped_points(bytes: &[u8]) -> Vec<u32> {
    let mut points = Vec::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        points.extend(chunk.valid().chars().map(u32::from));
        points.extend(chunk.invalid().iter().map(|byte| 0xdc00 + u32::from(*byte)));
    }
    points
}

/// The text of code points with U+FFFD where a lone surrogate stood: neither is a letter, a digit or a space, so the
/// word counts and searches of a brief give what Python's give.
pub(crate) fn lossy(points: &[u32]) -> String {
    points
        .iter()
        .map(|&point| char::from_u32(point).unwrap_or('\u{fffd}'))
        .collect()
}

/// The code points as JSON text a reader holds as Python holds the stream: each lone surrogate becomes its `\udXXX`
/// escape. `None` when a backslash sits before one (the raw character would be a bad escape; the written one, an
/// escaped backslash and a word).
pub(crate) fn json_text(points: &[u32]) -> Option<String> {
    let mut out = String::with_capacity(points.len());
    for &point in points {
        if let Some(c) = char::from_u32(point) {
            out.push(c);
            continue;
        }
        let slashes = out.len() - out.trim_end_matches('\\').len();
        if slashes % 2 == 1 {
            return None;
        }
        let _ = write!(out, "\\u{point:04x}");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{Errors, errors, json_text, python_text};
    #[cfg(unix)]
    use super::{Held, stream_held};
    use mem_core::config::Env;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn the_error_handler_follows_the_environment() {
        for (pairs, handler) in [
            (vec![], Some(Errors::Escape)),
            (vec![("LC_ALL", "C")], Some(Errors::Escape)),
            (vec![("LANG", "POSIX")], Some(Errors::Escape)),
            (vec![("PYTHONUTF8", "1")], Some(Errors::Escape)),
            (
                vec![("PYTHONUTF8", "1"), ("PYTHONIOENCODING", "utf-8")],
                Some(Errors::Strict),
            ),
            (
                vec![("PYTHONIOENCODING", "utf-8:surrogateescape")],
                Some(Errors::Escape),
            ),
            (vec![("PYTHONIOENCODING", "utf-8:replace")], None),
            (vec![("PYTHONIOENCODING", "latin-1")], None),
            (vec![("PYTHONUTF8", "0"), ("LC_ALL", "C")], None),
            (vec![("LANG", "en_US.UTF-8")], None),
        ] {
            let expected = if cfg!(windows)
                && pairs
                    .iter()
                    .all(|(name, _)| *name != "PYTHONUTF8" && *name != "PYTHONIOENCODING")
            {
                None
            } else {
                handler
            };
            assert_eq!(errors(&env(&pairs)), expected, "{pairs:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn bytes_that_are_not_utf8_are_held_as_the_stream_holds_them() {
        let escape = env(&[("PYTHONUTF8", "1")]);
        let strict = env(&[("PYTHONIOENCODING", "utf-8")]);
        // each byte of an undecodable sequence is escaped on its own, as `bytes.decode("utf-8", "surrogateescape")` does
        let bytes = b"a\xff\xe2\x82b\xed\xa0\x80\xf0\x9f\x98";
        let expected: Vec<u32> = vec![
            0x61, 0xdcff, 0xdce2, 0xdc82, 0x62, 0xdced, 0xdca0, 0xdc80, 0xdcf0, 0xdc9f, 0xdc98,
        ];
        assert_eq!(stream_held(bytes, &escape), Some(Held::Escaped(expected)));
        assert_eq!(stream_held(bytes, &strict), Some(Held::Undecodable));
        assert_eq!(stream_held(bytes, &env(&[("LANG", "en_US.UTF-8")])), None);
        assert_eq!(
            stream_held(b"ok", &strict),
            Some(Held::Text("ok".to_owned()))
        );
    }

    #[test]
    fn a_lone_surrogate_is_written_as_the_json_escape_unless_a_backslash_comes_before() {
        assert_eq!(
            json_text(&[0x22, 0x61, 0xdcff, 0x22]).as_deref(),
            Some("\"a\\udcff\"")
        );
        assert_eq!(
            json_text(&[0x5c, 0x5c, 0xdc80]).as_deref(),
            Some("\\\\\\udc80")
        );
        assert_eq!(json_text(&[0x5c, 0xdc80]), None);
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
            (vec![], !cfg!(windows)),
            (vec![("LANG", "C")], !cfg!(windows)),
            (vec![("LANG", "es_ES.ISO-8859-1")], false),
            (
                vec![("LC_ALL", "C"), ("LANG", "en_US.UTF-8")],
                !cfg!(windows),
            ),
            (vec![("LC_ALL", "C"), ("PYTHONUTF8", "0")], false),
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
