//! Mirrors `trim_logs` and `trim_logs_locked` of `memory_cli/core/store_history/commit.py`: the `.curation-log`
//! entries older than 30 days are blanked, once git holds the older states.
//!
//! A removed entry becomes an empty line, not a missing one. [`unread`] tells before any effect whether this port
//! reads every log line as Python does; a line it cannot judge, or a log with a carriage return (Python reads text
//! with universal newlines and writes back `\n`), is Python's.

use super::commit::lock;
use super::point::LOCK_WAIT;
use crate::platform::locks;
use crate::platform::safe_io::replace_file;
use crate::py::{dates, json};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `TRIM_DAYS`.
const TRIM_DAYS: i128 = 30;
/// `_LOG_FOLDERS`: the store's own curation logs (the empty name is the store itself).
const LOG_FOLDERS: [&str; 3] = ["", "syntheses", "memories"];
const LOG_NAME: &str = ".curation-log";
const PROJECTS_DIR: &str = "projects";
const MICROS_A_DAY: i128 = 86_400_000_000;

/// What `_entry_time` and the cutoff say of one line.
#[derive(Debug, PartialEq, Eq)]
enum Age {
    Old,
    /// Younger than the cutoff, blank, not JSON, undated or with a time `strptime` refuses.
    Kept,
    /// A line only Python's `json` or `strptime` can judge.
    Unsure,
}

/// The log files of the store: its own folders, then each folder under `projects/`.
fn logs(store: &Path) -> Vec<PathBuf> {
    let mut projects: Vec<PathBuf> = std::fs::read_dir(store.join(PROJECTS_DIR))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.is_dir())
        .collect();
    projects.sort();
    LOG_FOLDERS
        .iter()
        .map(|name| store.join(name))
        .chain(projects)
        .map(|folder| folder.join(LOG_NAME))
        .collect()
}

/// The lines of a log Python reads as text; `None` for a log it cannot read.
fn lines_of(path: &Path) -> Option<Vec<String>> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    Some(text.split('\n').map(str::to_owned).collect())
}

/// Microseconds since the epoch of a `%Y-%m-%dT%H:%M:%SZ` time of canonical shape; `Err(())` for a shape this port
/// does not read as `strptime` does, `Ok(None)` for one `strptime` refuses (a month 13, a second 60, year 0).
fn micros(text: &str) -> Result<Option<i128>, ()> {
    let Some(first) = text.chars().next() else {
        return Ok(None);
    };
    // `%Y` starts with four digits (any Unicode digit): a text that cannot start so is refused
    if first.is_ascii() && !first.is_ascii_digit() {
        return Ok(None);
    }
    let bytes = text.as_bytes();
    let canonical = bytes.len() == 20
        && b"nnnn-nn-nnTnn:nn:nnZ"
            .iter()
            .zip(bytes)
            .all(|(want, got)| match want {
                b'n' => got.is_ascii_digit(),
                _ => want == got,
            });
    if !canonical {
        return Err(());
    }
    let part = |from: usize, to: usize| text[from..to].parse::<i64>().unwrap_or(0);
    let (year, month, day) = (part(0, 4), part(5, 7), part(8, 10));
    let (hour, minute, second) = (part(11, 13), part(14, 16), part(17, 19));
    let Some(days) = dates::epoch_day(year, month, day).filter(|_| year >= 1) else {
        return Ok(None);
    };
    if hour > 23 || minute > 59 || second > 59 {
        return Ok(None);
    }
    let seconds = i128::from(days) * 86_400
        + i128::from(hour) * 3_600
        + i128::from(minute) * 60
        + i128::from(second);
    Ok(Some(seconds * 1_000_000))
}

fn age(line: &str, cutoff: i128) -> Age {
    if line.trim().is_empty() {
        return Age::Kept;
    }
    let value = match json::parse(line) {
        Ok(Some(value)) => value,
        Ok(None) => return Age::Kept,
        Err(json::OnlyPython) => return Age::Unsure,
    };
    let Some(Value::String(time)) = value.as_object().and_then(|entry| entry.get("t")) else {
        return Age::Kept;
    };
    match micros(time) {
        Err(()) => Age::Unsure,
        Ok(Some(when)) if when < cutoff => Age::Old,
        Ok(_) => Age::Kept,
    }
}

/// The cutoff: `now - TRIM_DAYS`, in microseconds as `datetime` counts.
fn cutoff(now: Duration) -> i128 {
    i128::try_from(now.as_micros()).unwrap_or(i128::MAX) - TRIM_DAYS * MICROS_A_DAY
}

/// Why Python must trim, `None` when this port reads every log as Python does. Reads only.
#[must_use]
pub fn unread(store: &Path, now: Duration) -> Option<&'static str> {
    let cutoff = cutoff(now);
    for path in logs(store) {
        let Some(lines) = lines_of(&path) else {
            continue;
        };
        if lines.iter().any(|line| line.contains('\r')) {
            return Some("a curation log with a carriage return");
        }
        if lines.iter().any(|line| age(line, cutoff) == Age::Unsure) {
            return Some("a curation log line only Python's json or strptime reads");
        }
    }
    None
}

/// `trim_logs`: blank the entries older than 30 days.
fn trim(store: &Path, now: Duration) {
    let cutoff = cutoff(now);
    for path in logs(store) {
        let Some(mut lines) = lines_of(&path) else {
            continue;
        };
        let mut changed = false;
        for line in &mut lines {
            if age(line, cutoff) == Age::Old {
                line.clear();
                changed = true;
            }
        }
        if changed {
            // a failed replace leaves the log as it was: the next pass trims
            let _ = replace_file(&path, lines.join("\n").as_bytes(), None);
        }
    }
}

/// `trim_logs_locked`: [`trim`] under the commit lock; nothing when the lock stays busy (the next pass trims).
pub fn trim_logs_locked(store: &Path, now: Duration) {
    let Ok(file) = lock(&store.join(".git"), LOCK_WAIT) else {
        return;
    };
    trim(store, now);
    locks::release(file);
}

#[cfg(test)]
mod tests {
    use super::{Age, age, cutoff, micros, trim_logs_locked, unread};
    use std::time::Duration;

    /// 2024-03-01T00:00:00Z.
    const NOW: Duration = Duration::from_hours(474_792);

    fn line(time: &str) -> String {
        format!("{{\"t\": \"{time}\", \"x\": 1}}")
    }

    #[test]
    fn a_line_is_old_past_thirty_days_and_kept_otherwise() {
        let at = cutoff(NOW);
        let mut cases = vec![
            ("2024-01-30T23:59:59Z", Age::Old),
            ("2024-01-31T00:00:00Z", Age::Kept),
            ("2024-03-01T00:00:00Z", Age::Kept),
            ("2024-13-01T00:00:00Z", Age::Kept),
            ("2024-02-30T00:00:00Z", Age::Kept),
            ("2020-01-01T00:00:60Z", Age::Kept),
            ("2020-01-01T24:00:00Z", Age::Kept),
            ("0000-01-01T00:00:00Z", Age::Kept),
            ("yesterday", Age::Kept),
            ("", Age::Kept),
            ("2020-1-1T0:0:0Z", Age::Unsure),
            ("2020-01-01t00:00:00z", Age::Unsure),
        ];
        let other = [
            ("", Age::Kept),
            ("  ", Age::Kept),
            ("not json", Age::Kept),
            ("[1]", Age::Kept),
            ("{}", Age::Kept),
            ("{\"t\": 5}", Age::Kept),
            ("{\"t\": \"\\ud800\"}", Age::Unsure),
            ("{\"t\": NaN}", Age::Unsure),
        ];
        for (time, want) in cases.drain(..) {
            assert_eq!(age(&line(time), at), want, "{time}");
        }
        for (text, want) in other {
            assert_eq!(age(text, at), want, "{text}");
        }
        assert_eq!(micros("1970-01-01T00:00:01Z"), Ok(Some(1_000_000)));
    }

    #[test]
    fn only_old_entries_become_empty_lines_in_every_log_folder() {
        let store = tempfile::tempdir().expect("tempdir");
        let git = store.path().join(".git");
        let project = store.path().join("projects").join("p");
        for folder in [&git, &project, &store.path().join("memories")] {
            std::fs::create_dir_all(folder).expect("mkdir");
        }
        let text = format!(
            "{}\n{}\n\n",
            line("2020-01-01T00:00:00Z"),
            line("2024-02-29T00:00:00Z")
        );
        let kept = format!("\n{}\n\n", line("2024-02-29T00:00:00Z"));
        for folder in [store.path(), &project, &store.path().join("memories")] {
            std::fs::write(folder.join(".curation-log"), &text).expect("write");
        }
        assert_eq!(unread(store.path(), NOW), None);
        trim_logs_locked(store.path(), NOW);
        for folder in [store.path(), &project, &store.path().join("memories")] {
            let now = std::fs::read_to_string(folder.join(".curation-log")).expect("read");
            assert_eq!(now, kept);
        }
    }

    #[test]
    fn a_log_with_a_carriage_return_or_a_line_only_python_reads_is_left_to_it() {
        let store = tempfile::tempdir().expect("tempdir");
        let log = store.path().join(".curation-log");
        std::fs::write(&log, "{}\r\n").expect("write");
        assert!(unread(store.path(), NOW).is_some());
        std::fs::write(&log, "{\"t\": NaN}\n").expect("write");
        assert!(unread(store.path(), NOW).is_some());
        std::fs::write(&log, "{}\n").expect("write");
        assert_eq!(unread(store.path(), NOW), None);
    }
}
