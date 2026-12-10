//! What Python's text-mode `sys.stdout` and `sys.stderr` do to a line end: on Windows `print()` and `.write()` turn
//! every `\n` into `\r\n`; elsewhere nothing changes. Bytes written to `sys.stdout.buffer` (`mem hook`'s
//! `hooks/dispatch.py` `_emit`) are not translated, so that path never calls this module.

use std::borrow::Cow;
use std::io::Write;

/// `bytes` as Python's text-mode stream writes them: with `windows`, each `\n` becomes `\r\n` (a `\r` before it stays,
/// as Python's translation does not look back).
#[must_use]
pub fn translate(bytes: &[u8], windows: bool) -> Cow<'_, [u8]> {
    if !windows || !bytes.contains(&b'\n') {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 16 + 1);
    for &byte in bytes {
        if byte == b'\n' {
            out.push(b'\r');
        }
        out.push(byte);
    }
    Cow::Owned(out)
}

/// `bytes` as this system's text-mode stream writes them.
#[must_use]
pub fn native(bytes: &[u8]) -> Cow<'_, [u8]> {
    translate(bytes, super::WINDOWS)
}

/// `print(text, end="", file=sys.stderr)`: a closed stderr changes nothing.
pub fn write_stderr(text: &str) {
    let _ = std::io::stderr().lock().write_all(&native(text.as_bytes()));
}

/// `print(text, end="")`: a closed stdout changes nothing here.
pub fn write_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out
        .write_all(&native(text.as_bytes()))
        .and_then(|()| out.flush());
}

#[cfg(test)]
mod tests {
    use super::translate;

    #[test]
    fn windows_text_mode_turns_each_newline_into_crlf() {
        assert_eq!(translate(b"a\nb\n\n", true).as_ref(), b"a\r\nb\r\n\r\n");
        assert_eq!(translate(b"a\r\nb", true).as_ref(), b"a\r\r\nb");
        assert_eq!(translate(b"", true).as_ref(), b"");
    }

    #[test]
    fn other_systems_write_the_bytes_unchanged() {
        assert_eq!(translate(b"a\nb\n", false).as_ref(), b"a\nb\n");
    }

    #[test]
    fn bytes_that_are_not_text_keep_every_other_byte() {
        assert_eq!(translate(b"\xff\n\x00", true).as_ref(), b"\xff\r\n\x00");
    }
}
