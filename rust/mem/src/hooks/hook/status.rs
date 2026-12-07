//! `mem hook session-index status` (a resumed session): the first line of the `cli-status` file the launchers leave in
//! the data folder, as `hooks/session_index.py::status_line` reads it. Standard input is read, and its content
//! ignored, before the line is printed, as Python does.

use mem_core::config::{self, Env};
use mem_core::py;

const STATUS_FILE: &str = "cli-status";

/// The status line with its newline, or nothing when the file is missing, not UTF-8 or starts with an empty line.
pub(crate) fn output(env: &Env) -> Vec<u8> {
    let Some(folder) = config::data_dir(env) else {
        return Vec::new();
    };
    let text = std::fs::read(folder.join(STATUS_FILE))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    match text.as_deref().map(py::first_line) {
        Some(line) if !line.is_empty() => format!("{line}\n").into_bytes(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::output;
    use mem_core::config::Env;

    fn state(file: Option<&[u8]>) -> (tempfile::TempDir, Env) {
        let dir = tempfile::tempdir().expect("temp dir");
        if let Some(bytes) = file {
            std::fs::write(dir.path().join("cli-status"), bytes).expect("write status");
        }
        let env = Env::from_pairs([("MEM_DATA", dir.path().to_str().expect("utf-8 path"))]);
        (dir, env)
    }

    #[test]
    fn prints_the_first_line_only_when_there_is_one() {
        for (file, printed) in [
            (Some(&b"cli ok\nsecond\n"[..]), "cli ok\n"),
            (Some(b"cli ok"), "cli ok\n"),
            (Some(b"a\r\nb"), "a\n"),
            (Some("\u{e9}t\u{e9}\u{2028}x".as_bytes()), "\u{e9}t\u{e9}\n"),
            (Some(b"\nlater"), ""),
            (Some(b""), ""),
            (Some(b"\xff\xfe"), ""),
            (None, ""),
        ] {
            let (_dir, env) = state(file);
            assert_eq!(output(&env), printed.as_bytes(), "{file:?}");
        }
    }
}
