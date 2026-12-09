//! The hook log (`core/hook_log.py`): one JSON line per hook run in `<data folder>/hooks/log.jsonl`, outside the
//! store. Holds no text and no path. `json.dumps` as Python writes it: `", "` and `": "` separators, keys in the order
//! given, ASCII escapes. Never fails.

use super::{Json, dumps, utc_now};
use crate::config::{self, Env};
use std::io::Write;

/// The line `hook_log.append` writes: the time `t` first, then `entry`.
#[must_use]
pub fn line(entry: &[(&str, Json)], now: &str) -> String {
    let mut fields: Vec<(&str, Json)> = vec![("t", Json::Str(now.to_owned()))];
    fields.extend(entry.iter().cloned());
    // Python writes the line through `os.open` without `O_BINARY`, so on Windows the C runtime turns `\n` into `\r\n`
    dumps(&fields) + if cfg!(windows) { "\r\n" } else { "\n" }
}

fn write(env: &Env, entry: &[(&str, Json)]) -> std::io::Result<()> {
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
        .write_all(line(entry, &utc_now()).as_bytes())
}

/// Appends `entry` to the log in the data folder `env` locates; every failure is ignored.
pub fn append(env: &Env, entry: &[(&str, Json)]) {
    let _ = write(env, entry);
}

#[cfg(test)]
mod tests {
    use super::{Json, line};

    #[test]
    fn the_line_is_what_json_dumps_writes() {
        let text = line(
            &[
                ("hook", Json::Str("session-start".to_owned())),
                ("phase", Json::Str("done\u{e9}\"".to_owned())),
                ("ms", Json::Int(12)),
                ("committed", Json::Bool(false)),
            ],
            "2026-12-07T10:00:00Z",
        );
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(
            text,
            format!(
                "{{\"t\": \"2026-12-07T10:00:00Z\", \"hook\": \"session-start\", \"phase\": \"done\\u00e9\\\"\", \
                 \"ms\": 12, \"committed\": false}}{end}"
            )
        );
    }
}
