//! The usage log: one JSON line per command, in the data folder, as `commands.common.log_usage` writes it.
//! It never fails and never changes what a command prints.

use crate::config::{self, Env};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// A JSON value the usage entries are made of.
#[derive(Clone)]
pub enum Json {
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<Json>),
    /// An object; the keys keep the order given, as a Python dict does.
    Obj(Vec<(String, Json)>),
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let n = u32::from(c);
                if let Some(surrogate) = crate::files::surrogate_of(c) {
                    let _ = write!(out, "\\u{surrogate:04x}");
                } else if n > 0xffff {
                    let m = n - 0x1_0000;
                    let _ = write!(
                        out,
                        "\\u{:04x}\\u{:04x}",
                        0xd800 + (m >> 10),
                        0xdc00 + (m & 0x3ff)
                    );
                } else {
                    let _ = write!(out, "\\u{n:04x}");
                }
            }
        }
    }
    out.push('"');
}

impl Json {
    fn write(&self, out: &mut String) {
        match self {
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => {
                let _ = write!(out, "{n}");
            }
            Json::Str(text) => write_string(out, text),
            Json::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(pairs) => {
                out.push('{');
                for (i, (key, value)) in pairs.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_string(out, key);
                    out.push_str(": ");
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// `json.dumps` of an object with the default separators and ASCII escapes.
fn dumps(entry: &[(&str, Json)]) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in entry.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_string(&mut out, key);
        out.push_str(": ");
        value.write(&mut out);
    }
    out.push('}');
    out
}

/// `_is_outside`: both sides through `Path.resolve()`, which accepts a missing path.
/// `_is_outside`: an unreadable working folder (`cwd` is `None`) counts as outside, as Python's `OSError` branch.
fn outside(root: &Path, cwd: Option<&Path>) -> bool {
    cwd.is_none_or(|cwd| !resolve(cwd).starts_with(resolve(root)))
}

/// Windows' `canonicalize` answers in verbatim form (`\\?\C:\x`, `\\?\UNC\server\share`), where Python's
/// `Path.resolve()` gives `C:\x` and `\\server\share`: drop the prefix so paths compare equal as text. Unchanged on Unix.
fn without_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return std::path::PathBuf::from(format!(r"\\{unc}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => std::path::PathBuf::from(rest),
        _ => path,
    }
}

/// `Path.resolve()` of a path that may not exist: made absolute, the deepest existing ancestor resolved, the rest
/// appended with its `.` and `..` folded away (as `os.path.realpath` does for a tail that is not there).
pub(crate) fn resolve(path: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let parts: Vec<Component> = absolute.components().collect();
    for existing in (1..=parts.len()).rev() {
        let prefix: std::path::PathBuf = parts[..existing].iter().collect();
        let Ok(done) = prefix.canonicalize() else {
            continue;
        };
        let mut done = without_verbatim(done);
        let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
        for part in &parts[existing..] {
            match part {
                Component::Normal(name) => rest.push(name),
                // `..` cancels the last name kept, else climbs out of the resolved part
                Component::ParentDir if rest.pop().is_none() => {
                    done.pop();
                }
                _ => {}
            }
        }
        return rest.into_iter().fold(done, |acc, part| acc.join(part));
    }
    absolute
}

/// Appends `entry` (after the time `t`, and `outside` when a store is given) to the usage log. `MEM_USAGE_LOG=0`
/// turns it off; the log is never written inside the store. `cwd` is `None` when the working folder cannot be read.
pub fn log_usage(
    root: Option<&Path>,
    entry: &[(&str, Json)],
    env: &Env,
    now: &str,
    cwd: Option<&Path>,
) {
    if env.get("MEM_USAGE_LOG") == Some("0") {
        return;
    }
    let _ = append(root, entry, env, now, cwd);
}

fn append(
    root: Option<&Path>,
    entry: &[(&str, Json)],
    env: &Env,
    now: &str,
    cwd: Option<&Path>,
) -> std::io::Result<()> {
    let Some(data) = config::data_dir(env) else {
        return Ok(());
    };
    let path = data.join("usage").join("log.jsonl");
    let mut fields: Vec<(&str, Json)> = vec![("t", Json::Str(now.to_owned()))];
    fields.extend(entry.iter().cloned());
    if let Some(root) = root {
        fields.push(("outside", Json::Bool(outside(root, cwd))));
        if resolve(&path).starts_with(resolve(root)) {
            return Ok(());
        }
    }
    // Python writes the line through `os.open` without `O_BINARY`, so on Windows the C runtime turns `\n` into `\r\n`.
    let line = dumps(&fields) + if cfg!(windows) { "\r\n" } else { "\n" };
    std::fs::create_dir_all(path.parent().expect("the log has a folder"))?;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    options.open(path)?.write_all(line.as_bytes())
}

/// The current time as `%Y-%m-%dT%H:%M:%SZ` in UTC.
#[must_use]
pub fn utc_now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// `utc_stamp`: [`utc_now`], or the instant `MEM_TEST_NOW` names when `MEM_TEST_CLOCK=1` pins it (a test-only
/// override both implementations honor, so the suite can compare the `t` of their log lines).
#[must_use]
pub fn utc_stamp(env: &Env) -> String {
    let pinned = env.get("MEM_TEST_CLOCK") == Some("1") && env.get("MEM_TEST_NOW").is_some();
    pinned
        .then(|| crate::session::now(env))
        .and_then(rounded_timestamp)
        .map_or_else(utc_now, |at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// `datetime.fromtimestamp(seconds, UTC)` down to the second: the fraction is first rounded to microseconds, half
/// to even, so `1796544000.9999996` is the next second.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a pinned instant is a handful of seconds since the epoch"
)]
fn rounded_timestamp(seconds: f64) -> Option<jiff::Timestamp> {
    if !seconds.is_finite() {
        return None;
    }
    let micros = (seconds.fract() * 1e6).round_ties_even();
    let carry = if micros >= 1e6 {
        1
    } else if micros < 0.0 {
        -1
    } else {
        0
    };
    jiff::Timestamp::from_second(seconds.trunc() as i64 + carry).ok()
}

#[cfg(test)]
mod tests {
    use super::{Json, dumps, outside, utc_stamp};
    use crate::config::Env;
    use std::path::Path;

    #[test]
    fn a_missing_root_or_folder_still_compares_by_its_resolved_path() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("missing-store");
        // Python's non-strict `resolve()`: a missing root is still an ancestor of a folder below it.
        assert!(!outside(&root, Some(&root.join("a/../b"))));
        assert!(outside(&root, Some(&dir.path().join("elsewhere"))));
        assert!(outside(&root, Some(&root.join(".."))));
    }

    #[test]
    fn an_unreadable_working_folder_counts_as_outside() {
        // Python's `_is_outside` answers True when `Path.cwd()` raises.
        assert!(outside(Path::new("/any/store"), None));
    }

    #[test]
    fn verbatim_paths_lose_their_prefix_like_python_resolve() {
        for (raw, want) in [
            (r"\\?\C:\Users\x", r"C:\Users\x"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"\\?\Volume{1}\x", r"\\?\Volume{1}\x"),
            ("/home/x", "/home/x"),
        ] {
            assert_eq!(
                super::without_verbatim(raw.into()),
                std::path::PathBuf::from(want)
            );
        }
    }

    #[test]
    fn resolve_makes_a_missing_path_absolute_and_folds_its_dots() {
        let here = super::resolve(Path::new("."));
        assert_eq!(
            super::resolve(Path::new("zz-missing")),
            here.join("zz-missing")
        );
        assert_eq!(super::resolve(Path::new("zz-missing/../b")), here.join("b"));
        assert_eq!(super::resolve(&here.join("a/./b/..")), here.join("a"));
    }

    #[test]
    fn dumps_matches_json_dumps_with_ascii_escapes() {
        let entry = [
            ("cmd", Json::Str("show".into())),
            (
                "paths",
                Json::List(vec![Json::Str("a\"b\\c\n\u{e9}\u{1f600}\u{7f}".into())]),
            ),
            ("outline", Json::Bool(false)),
            ("sections", Json::List(vec![])),
            ("limit", Json::Int(10)),
            (
                "filters",
                Json::Obj(vec![("topic".into(), Json::Str("x".into()))]),
            ),
            ("none", Json::Obj(vec![])),
        ];
        assert_eq!(
            dumps(&entry),
            r#"{"cmd": "show", "paths": ["a\"b\\c\n\u00e9\ud83d\ude00\u007f"], "outline": false, "sections": [], "limit": 10, "filters": {"topic": "x"}, "none": {}}"#
        );
    }

    #[test]
    fn an_invalid_byte_stand_in_is_a_lone_surrogate() {
        let text = format!("{}", char::from_u32(0x10_ff00 + 0xe9).unwrap());
        let mut out = String::new();
        super::write_string(&mut out, &text);
        assert_eq!(out, "\"\\udce9\"");
    }

    #[test]
    fn the_stamp_is_pinned_only_with_the_test_clock_flag() {
        let pinned = Env::from_pairs([("MEM_TEST_CLOCK", "1"), ("MEM_TEST_NOW", "1796544000.9")]);
        assert_eq!(utc_stamp(&pinned), "2026-12-06T08:00:00Z");
        let rounds_up = Env::from_pairs([
            ("MEM_TEST_CLOCK", "1"),
            ("MEM_TEST_NOW", " 1_796_544_000.9999996\n"),
        ]);
        assert_eq!(utc_stamp(&rounds_up), "2026-12-06T08:00:01Z");
        let unflagged = Env::from_pairs([("MEM_TEST_NOW", "1796544000")]);
        assert_ne!(utc_stamp(&unflagged), "2026-12-06T08:00:00Z");
        assert!(utc_stamp(&Env::default()).ends_with('Z'));
    }
}
