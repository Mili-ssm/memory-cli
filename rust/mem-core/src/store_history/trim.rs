//! Mirrors `trim_logs` and `trim_logs_locked` of `memory_cli/core/store_history/commit.py`: the `.curation-log`
//! entries older than 30 days are blanked, once git holds the older states.
//!
//! A removed entry becomes an empty line, not a missing one. Logs are read as Python's `read_text` does (universal
//! newlines: `\r\n` and a lone `\r` end a line like `\n`) and written back joined by `\n`. [`unread`] tells before
//! any effect whether this port reads every log line as Python does; a line it cannot judge is Python's. A line
//! appended after that check is re-checked under the lock ([`trim_logs_locked`]).
//!
//! Python's `trim_logs` says: "Call it only for a store whose git history is intact." The callers gate it: a
//! curation pass trims only when the commit did not fail and no automatic run holds the store.

use super::commit::lock;
use super::point::LOCK_WAIT;
use crate::platform::locks;
use crate::platform::safe_io::replace_file;
use crate::py::{dates, json};
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

/// `TRIM_DAYS`.
const TRIM_DAYS: i128 = 30;
/// `_LOG_FOLDERS`: the store's own curation logs (the empty name is the store itself).
const LOG_FOLDERS: [&str; 3] = ["", "syntheses", "memories"];
use crate::platform::store_write::CURATION_LOG as LOG_NAME;
const PROJECTS_DIR: &str = "projects";
const MICROS_A_DAY: i128 = 86_400_000_000;

/// What `_entry_time` and the cutoff say of one line.
#[derive(Debug, PartialEq, Eq)]
enum Age {
    Old,
    /// Younger than the cutoff, blank, not JSON, undated or with a time `strptime` refuses. Accepted divergence: a
    /// time in fullwidth digits, which Python's `strptime` reads and blanks when old, is kept here ([`TIME`] takes
    /// ASCII digits only).
    Kept,
    /// A line whose JSON is out of the float range or nested past 128: only Python reads it.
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

/// The lines of a log Python reads as text (`read_text`: universal newlines); `None` for a log it cannot read.
fn lines_of(path: &Path) -> Option<Vec<String>> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    Some(
        text.replace("\r\n", "\n")
            .replace('\r', "\n")
            .split('\n')
            .map(str::to_owned)
            .collect(),
    )
}

/// `strptime("%Y-%m-%dT%H:%M:%SZ")` as Python's own pattern reads it: one or two digits for the month to the second,
/// `T` and `Z` in either case. ASCII digits only: a time spelled with other digits is read as no time here (the entry
/// is kept, never blanked).
static TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "^([0-9]{4})-(1[0-2]|0[1-9]|[1-9])-(3[01]|[12][0-9]|0[1-9]|[1-9]| [1-9])[Tt]\
         (2[0-3]|[01][0-9]|[0-9]):([0-5][0-9]|[0-9]):(6[01]|[0-5][0-9]|[0-9])[Zz]$",
    )
    .expect("a valid pattern")
});

/// Microseconds since the epoch of a time `strptime` reads; `None` for one it refuses (a month 13, a second 60,
/// year 0, any other shape).
fn micros(text: &str) -> Option<i128> {
    let found = TIME.captures(text)?;
    let part = |at: usize| found[at].trim().parse::<i64>().unwrap_or(0);
    let (year, month, day) = (part(1), part(2), part(3));
    let (hour, minute, second) = (part(4), part(5), part(6));
    let days = dates::epoch_day(year, month, day).filter(|_| year >= 1)?;
    if second > 59 {
        return None;
    }
    let seconds = i128::from(days) * 86_400
        + i128::from(hour) * 3_600
        + i128::from(minute) * 60
        + i128::from(second);
    Some(seconds * 1_000_000)
}

fn age(line: &str, cutoff: i128) -> Age {
    if line.trim().is_empty() {
        return Age::Kept;
    }
    let value = match json::parse_wide(line) {
        Ok(Some(value)) => value,
        Ok(None) => return Age::Kept,
        Err(json::OnlyPython) => return Age::Unsure,
    };
    let Some(Value::String(time)) = value.as_object().and_then(|entry| entry.get("t")) else {
        return Age::Kept;
    };
    match micros(time) {
        Some(when) if when < cutoff => Age::Old,
        _ => Age::Kept,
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
///
/// Precondition (Python's): the store's git history is intact; the caller trims only after a commit that did not
/// fail and while no automatic run holds the store. The logs are checked again under the lock: a line only Python
/// reads, appended since [`unread`] looked, leaves every log as it is (the next pass trims).
pub fn trim_logs_locked(store: &Path, now: Duration) {
    trim_waiting(store, now, LOCK_WAIT);
}

fn trim_waiting(store: &Path, now: Duration, wait: Duration) {
    let Ok(file) = lock(&store.join(".git"), wait) else {
        return;
    };
    if unread(store, now).is_none() {
        trim(store, now);
    }
    locks::release(file);
}

#[cfg(test)]
mod tests {
    use super::{Age, age, cutoff, lock, micros, trim_logs_locked, trim_waiting, unread};
    use crate::platform::locks;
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
            ("2020-1-1T0:0:0Z", Age::Old),
            ("2020-01-01t00:00:00z", Age::Old),
            ("2020-01-01 00:00:00Z", Age::Kept),
            ("2020-01-01T00:00:00", Age::Kept),
        ];
        let other = [
            ("", Age::Kept),
            ("  ", Age::Kept),
            ("not json", Age::Kept),
            ("[1]", Age::Kept),
            ("{}", Age::Kept),
            ("{\"t\": 5}", Age::Kept),
            ("{\"t\": \"\\ud800\"}", Age::Kept),
            ("{\"t\": NaN}", Age::Kept),
            ("{\"t\": 1e999}", Age::Unsure),
            ("{\"t\": \"2020-01-01T00:00:00Z\", \"x\": NaN}", Age::Old),
        ];
        for (time, want) in cases.drain(..) {
            assert_eq!(age(&line(time), at), want, "{time}");
        }
        for (text, want) in other {
            assert_eq!(age(text, at), want, "{text}");
        }
        assert_eq!(micros("1970-01-01T00:00:01Z"), Some(1_000_000));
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
    fn only_a_line_python_alone_reads_is_unread_and_a_carriage_return_is_not() {
        let store = tempfile::tempdir().expect("tempdir");
        let log = store.path().join(".curation-log");
        std::fs::write(&log, "{}\r\n").expect("write");
        assert_eq!(unread(store.path(), NOW), None);
        std::fs::write(&log, "{\"t\": 1e999}\n").expect("write");
        assert!(unread(store.path(), NOW).is_some());
        std::fs::write(&log, "{}\n").expect("write");
        assert_eq!(unread(store.path(), NOW), None);
    }

    #[test]
    fn a_crlf_or_lone_cr_log_is_trimmed_and_written_back_with_newlines() {
        let store = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(store.path().join(".git")).expect("mkdir");
        let log = store.path().join(".curation-log");
        let (old, new) = (line("2020-01-01T00:00:00Z"), line("2024-02-29T00:00:00Z"));
        for sep in ["\r\n", "\r"] {
            std::fs::write(&log, format!("{old}{sep}{new}{sep}")).expect("write");
            trim_logs_locked(store.path(), NOW);
            let text = std::fs::read_to_string(&log).expect("read");
            assert_eq!(text, format!("\n{new}\n"), "{sep:?}");
        }
    }

    #[test]
    fn a_busy_commit_lock_leaves_the_logs() {
        let store = tempfile::tempdir().expect("tempdir");
        let git = store.path().join(".git");
        std::fs::create_dir(&git).expect("mkdir");
        let log = store.path().join(".curation-log");
        let text = format!("{}\n", line("2020-01-01T00:00:00Z"));
        std::fs::write(&log, &text).expect("write");
        let held = lock(&git, Duration::ZERO).expect("lock");
        trim_waiting(store.path(), NOW, Duration::ZERO);
        locks::release(held);
        assert_eq!(std::fs::read_to_string(&log).expect("read"), text);
    }

    #[test]
    fn a_line_only_python_reads_appended_before_the_lock_leaves_every_log() {
        let store = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(store.path().join(".git")).expect("mkdir");
        let log = store.path().join(".curation-log");
        let text = format!("{}\n{{\"t\": 1e999}}\n", line("2020-01-01T00:00:00Z"));
        std::fs::write(&log, &text).expect("write");
        trim_logs_locked(store.path(), NOW);
        assert_eq!(std::fs::read_to_string(&log).expect("read"), text);
    }
}
