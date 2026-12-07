//! The hook log (`core/hook_log.py`): one JSON line per hook run in `<data folder>/hooks/log.jsonl`, outside the
//! store. Holds no text and no path. `json.dumps` as Python writes it: `", "` and `": "` separators, keys in the order
//! given, ASCII escapes. Never fails.

use mem_core::config::{self, Env};
use mem_core::usage::{Json, dumps, utc_now};
use std::io::Write;

/// What `session_start` records for a `session-index` hook run.
pub(super) struct Entry<'a> {
    pub host: &'a str,
    pub source: Option<&'a str>,
    pub millis: i64,
    pub chars: usize,
    pub stats: mem_core::memories::rules::Stats,
}

fn number(count: usize) -> Json {
    Json::Int(i64::try_from(count).unwrap_or(i64::MAX))
}

/// The line `hook_log.append` writes, with the time `t` first.
fn line(entry: &Entry, now: String) -> String {
    let source = entry.source.map_or(Json::Null, |s| Json::Str(s.to_owned()));
    let text = dumps(&[
        ("t", Json::Str(now)),
        ("hook", Json::Str("session-index".to_owned())),
        ("host", Json::Str(entry.host.to_owned())),
        ("source", source),
        ("ms", Json::Int(entry.millis)),
        ("chars", number(entry.chars)),
        ("rules", number(entry.stats.rules)),
        ("rules_left", number(entry.stats.rules_left)),
        ("rules_chars", number(entry.stats.rules_chars)),
    ]);
    text + "\n"
}

fn write(env: &Env, entry: &Entry) -> std::io::Result<()> {
    let Some(folder) = config::data_dir(env) else {
        return Ok(());
    };
    let folder = folder.join("hooks");
    std::fs::create_dir_all(&folder)?;
    let mut options = std::fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    // one `write`, as Python's `os.write`: concurrent hooks append whole lines
    options
        .open(folder.join("log.jsonl"))?
        .write_all(line(entry, utc_now()).as_bytes())
}

/// Appends the entry to the log in the data folder `env` locates; every failure is ignored.
pub(super) fn append(env: &Env, entry: &Entry) {
    let _ = write(env, entry);
}

#[cfg(test)]
mod tests {
    use super::{Entry, line};
    use mem_core::memories::rules::Stats;

    #[test]
    fn the_line_is_what_json_dumps_writes() {
        let entry = Entry {
            host: "claude",
            source: Some("st\u{e9}\"\u{1f600}\n"),
            millis: 12,
            chars: 345,
            stats: Stats {
                rules: 3,
                rules_left: 1,
                rules_chars: 99,
            },
        };
        assert_eq!(
            line(&entry, "2026-12-07T10:00:00Z".to_owned()),
            "{\"t\": \"2026-12-07T10:00:00Z\", \"hook\": \"session-index\", \"host\": \"claude\", \
             \"source\": \"st\\u00e9\\\"\\ud83d\\ude00\\n\", \"ms\": 12, \"chars\": 345, \"rules\": 3, \
             \"rules_left\": 1, \"rules_chars\": 99}\n"
        );
        let none = Entry {
            source: None,
            ..entry
        };
        assert!(line(&none, String::new()).contains("\"source\": null, "));
    }
}
