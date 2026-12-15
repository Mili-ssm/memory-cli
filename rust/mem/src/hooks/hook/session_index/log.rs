//! The hook log (`core/hook_log.py`): one JSON line per hook run in `<data folder>/hooks/log.jsonl`, outside the
//! store. Holds no text and no path. `json.dumps` as Python writes it: `", "` and `": "` separators, keys in the order
//! given, ASCII escapes. Never fails.

use mem_core::config::Env;
use mem_core::usage::{Json, hook_log};

/// What `session_start` records for a `session-index` hook run.
pub(in crate::hooks) struct Entry<'a> {
    pub host: &'a str,
    pub source: Option<&'a str>,
    pub millis: i64,
    pub chars: usize,
    pub stats: mem_core::memories::rules::Stats,
}

fn number(count: usize) -> Json {
    Json::Int(i64::try_from(count).unwrap_or(i64::MAX))
}

/// What `hook_log.append` is given.
fn fields<'a>(entry: &'a Entry) -> Vec<(&'a str, Json)> {
    let source = entry.source.map_or(Json::Null, |s| Json::Str(s.to_owned()));
    vec![
        ("hook", Json::Str("session-index".to_owned())),
        ("host", Json::Str(entry.host.to_owned())),
        ("source", source),
        ("ms", Json::Int(entry.millis)),
        ("chars", number(entry.chars)),
        ("rules", number(entry.stats.rules)),
        ("rules_left", number(entry.stats.rules_left)),
        ("rules_chars", number(entry.stats.rules_chars)),
    ]
}

/// Appends the entry to the log in the data folder `env` locates; every failure is ignored.
pub(in crate::hooks) fn append(env: &Env, entry: &Entry) {
    hook_log::append(env, &fields(entry));
}

#[cfg(test)]
mod tests {
    use super::{Entry, fields};
    use mem_core::memories::rules::Stats;
    use mem_core::usage::hook_log::line;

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
        // the line ends as Python's `os.write` on a text-mode descriptor leaves it: `\r\n` on Windows
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(
            line(&fields(&entry), "2026-12-07T10:00:00Z"),
            format!(
                "{{\"t\": \"2026-12-07T10:00:00Z\", \"hook\": \"session-index\", \"host\": \"claude\", \
                 \"source\": \"st\\u00e9\\\"\\ud83d\\ude00\\n\", \"ms\": 12, \"chars\": 345, \"rules\": 3, \
                 \"rules_left\": 1, \"rules_chars\": 99}}{end}"
            )
        );
        let none = Entry {
            source: None,
            ..entry
        };
        assert!(line(&fields(&none), "").contains("\"source\": null, "));
    }
}
