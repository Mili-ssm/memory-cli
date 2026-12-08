//! The failed-check cache of the launcher (`forget_failed_check` of `hooks/session_index.py`).

use mem_core::config::{self, Env};
use mem_core::py::universal_newlines;

const CHECK_FILE: &str = "cli-check";

/// Drops a cached `fail` verdict of the launcher's protocol check (its second tab field), so the next launcher call
/// checks the CLI again; any other verdict stays. Every failure is ignored.
pub(super) fn forget_failed(env: &Env) {
    let Some(folder) = config::data_dir(env) else {
        return;
    };
    let cache = folder.join(CHECK_FILE);
    let Some(text) = std::fs::read(&cache)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
    else {
        return;
    };
    let text = universal_newlines(&text);
    if first_line_of(&text).split('\t').nth(1) == Some("fail") {
        let _ = std::fs::remove_file(cache);
    }
}

/// `text.split("\n", 1)[0]`: `first_line` splits on every Unicode line boundary, this on `\n` only.
fn first_line_of(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::forget_failed;
    use mem_core::config::Env;

    #[test]
    fn only_a_fail_verdict_in_the_second_field_is_dropped() {
        for (content, kept) in [
            ("1\tfail\nx", false),
            ("1\tfail", false),
            ("1\tfail\r\nx", false),
            ("1\tok\n", true),
            ("1\tfailed\n", true),
            ("fail\n", true),
            ("1\t\tfail\n", true),
            ("ok\n1\tfail\n", true),
            ("", true),
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let file = dir.path().join("cli-check");
            std::fs::write(&file, content).expect("write");
            let env = Env::from_pairs([("MEM_DATA", dir.path().to_str().expect("utf-8"))]);
            forget_failed(&env);
            assert_eq!(file.exists(), kept, "{content:?}");
        }
    }
}
