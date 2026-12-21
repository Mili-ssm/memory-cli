//! `mem-integrate status` (`cmd_status`): the last run's id, state, cost, groups and failure lines.

use super::{NAME, Places};
use mem_core::integrate::state::{Read, RunRecord, last_run_id, read_record};
use mem_core::platform::text_mode::{write_stderr, write_stdout};

/// The lines `status` prints for a record.
fn lines(record: &RunRecord) -> Vec<String> {
    let undone = record.groups.iter().filter(|g| g.undone).count();
    let state = if !record.failures.is_empty() {
        "failed"
    } else if !record.groups.is_empty() && undone == record.groups.len() {
        "undone"
    } else {
        "ok"
    };
    let mut out = vec![
        format!("run: {} (started {})", record.run_id, record.started),
        format!("state: {state}"),
        format!("cost: {:.3} USD", record.cost_usd()),
        format!("groups: {}", record.groups.len()),
        format!("undone: {undone}"),
    ];
    out.extend(record.failures.iter().map(|text| format!("failed: {text}")));
    out
}

pub(super) fn command(places: &Places) -> i32 {
    let found = last_run_id(&places.folder).map(|id| read_record(&places.folder, &id));
    let record = match found {
        None | Some(Ok(Read::Missing)) => {
            write_stdout("mem-integrate: no run yet\n");
            return 0;
        }
        Some(Ok(Read::Record(record))) => record,
        Some(Ok(Read::Odd(why))) => return unreadable(&why),
        Some(Err(why)) => return unreadable(&why.0),
    };
    for line in lines(&record) {
        write_stdout(&format!("{line}\n"));
    }
    0
}

/// A record Python reads and then fails on (a traceback, exit 1): nothing is printed of it, nothing is written.
fn unreadable(why: &str) -> i32 {
    write_stderr(&format!(
        "{NAME}: the last run's record cannot be read: {why}\n"
    ));
    1
}

#[cfg(test)]
mod tests {
    use super::lines;
    use mem_core::integrate::state::{GroupRecord, RunRecord};

    fn group(undone: bool) -> GroupRecord {
        GroupRecord {
            handles: vec!["s:x".into()],
            group_id: "g".into(),
            kind: "integrate".into(),
            undone,
        }
    }

    #[test]
    fn the_state_follows_the_failures_and_the_groups() {
        let mut record = RunRecord::new("r", "t");
        let state = |record: &RunRecord| lines(record)[1].clone();
        assert_eq!(state(&record), "state: ok");
        record.groups = vec![group(true), group(true)];
        assert_eq!(state(&record), "state: undone");
        record.groups.push(group(false));
        assert_eq!(state(&record), "state: ok");
        record.failures.push("budget spent".into());
        assert_eq!(state(&record), "state: failed");
        assert_eq!(lines(&record).last().unwrap(), "failed: budget spent");
    }
}
