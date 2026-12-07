//! The session's `CLAUDE_ENV_FILE`, as `hooks/env_file.py`: lines `export NAME=VALUE`, VALUE quoted as bash
//! `printf %q` does, except that a value with a byte outside printable ASCII is always written in the `$'...'` form
//! with octal bytes.

use mem_core::config::Env;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write;

const ENV_FILE: &str = "CLAUDE_ENV_FILE";

/// Printable ASCII that `printf %q` leaves bare (`~` and `#` only where they mean nothing).
fn is_safe(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"%+-./:=@_~#".contains(&byte)
}

/// One byte inside `$'...'`.
fn ansi(byte: u8, out: &mut String) {
    match byte {
        7 => out.push_str("\\a"),
        8 => out.push_str("\\b"),
        27 => out.push_str("\\E"),
        12 => out.push_str("\\f"),
        10 => out.push_str("\\n"),
        13 => out.push_str("\\r"),
        9 => out.push_str("\\t"),
        11 => out.push_str("\\v"),
        0x27 | 0x5C => {
            out.push('\\');
            out.push(char::from(byte));
        }
        0x20..0x7F => out.push(char::from(byte)),
        _ => {
            let _ = write!(out, "\\{byte:03o}");
        }
    }
}

/// `bash_quote`: `value` as `printf %q` prints it: backslash-escaped, `''` when empty, `$'...'` for control or
/// non-ASCII bytes.
pub(super) fn bash_quote(value: &str) -> String {
    let data = value.as_bytes();
    if data.is_empty() {
        return "''".to_owned();
    }
    let mut out = String::new();
    if data.iter().any(|byte| !(0x20..0x7F).contains(byte)) {
        out.push_str("$'");
        for byte in data {
            ansi(*byte, &mut out);
        }
        out.push('\'');
        return out;
    }
    for (index, byte) in data.iter().enumerate() {
        // `~` opens a tilde expansion at the start or after `=` or `:`; `#` starts a comment only at the start
        let tilde = *byte == b'~' && (index == 0 || matches!(data[index - 1], b'=' | b':'));
        let hash = *byte == b'#' && index == 0;
        if !is_safe(*byte) || tilde || hash {
            out.push('\\');
        }
        out.push(char::from(*byte));
    }
    out
}

/// Appends `export NAME=VALUE` to the session's env file, one open and write each; nothing without one, and a file
/// that cannot be written is not an error (the hook never disturbs the session).
pub(super) fn export(env: &Env, name: &str, value: &str) {
    let Some(path) = env.get(ENV_FILE) else {
        return;
    };
    let line = format!("export {name}={}\n", bash_quote(value));
    if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::bash_quote;

    #[test]
    fn values_are_quoted_as_the_python_does() {
        for (value, want) in [
            ("", "''"),
            ("plain/path-1.2:x=y@z_%+", "plain/path-1.2:x=y@z_%+"),
            ("a b", "a\\ b"),
            ("it's $x \"q\" !", "it\\'s\\ \\$x\\ \\\"q\\\"\\ \\!"),
            ("~/x", "\\~/x"),
            ("a~b", "a~b"),
            ("k=~v", "k=\\~v"),
            ("p:~v", "p:\\~v"),
            ("#x", "\\#x"),
            ("a#x", "a#x"),
            ("tab\there", "$'tab\\there'"),
            ("a\nb", "$'a\\nb'"),
            (
                "q'\\ x\x1b\x07\x08\x0b\x0c\r",
                "$'q\\'\\\\ x\\E\\a\\b\\v\\f\\r'",
            ),
            ("caf\u{e9}", "$'caf\\303\\251'"),
            ("\x7f\x01", "$'\\177\\001'"),
        ] {
            assert_eq!(bash_quote(value), want, "{value:?}");
        }
    }
}
