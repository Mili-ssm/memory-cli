//! `mem-settle status` and `ack` (`cmd_status`, `cmd_ack`): what the last run left, and the failure line cleared.
//! Both read the status file first; a value whose Python text this port does not print leaves the call to Python.

use super::plan::state_of;
use crate::driver::jobs::{self, STALE_RUNNING_SECONDS};
use mem_core::config::Env;
use mem_core::platform::files;
use mem_core::platform::text_mode;
use mem_core::py::json::value::PyValue;
use mem_core::py::repr_float;
use std::path::Path;

/// `str(value)` of a JSON scalar; `None` for a list or an object, whose `repr` this port does not print.
fn text_of(value: &PyValue) -> Option<String> {
    Some(match value {
        PyValue::Null => "None".to_owned(),
        PyValue::Bool(flag) => if *flag { "True" } else { "False" }.to_owned(),
        PyValue::Int(n) => n.to_string(),
        PyValue::Big(digits) => digits.clone(),
        PyValue::Float(f) => repr_float(*f),
        PyValue::Str(text) => text.clone(),
        PyValue::LoneStr(_) | PyValue::List(_) | PyValue::Dict(_) => return None,
    })
}

/// `float(value or 0)` for what the status holds: a number, a bool, or a falsy value; `None` for a text.
fn seconds_of(value: Option<&PyValue>) -> Option<f64> {
    match value {
        None => Some(0.0),
        Some(value) if !value.truthy() => Some(0.0),
        value => jobs::number(value),
    }
}

/// The lines `status` prints, or `None` when one of them is a value this port does not read as Python does.
fn lines(data: &[(String, PyValue)], now: f64) -> Option<Vec<String>> {
    if data.is_empty() {
        return Some(vec!["no settling run yet".to_owned()]);
    }
    let get = |key: &str| data.iter().find(|(name, _)| name == key).map(|(_, v)| v);
    let started = seconds_of(get("started"))?;
    let mut shown = get("state").map_or_else(|| Some("?".to_owned()), text_of)?;
    if get("state") == Some(&PyValue::Str("running".to_owned()))
        && now - started > STALE_RUNNING_SECONDS
    {
        "failed (a run that did not finish)".clone_into(&mut shown);
    }
    let cost = seconds_of(get("cost"))?;
    let pairs = get("pairs").map_or_else(|| Some("0".to_owned()), text_of)?;
    let mut out = vec![format!(
        "last run: {}, state {shown}, cost {cost:.3} USD, pairs {pairs}",
        jobs::stamp(started)?
    )];
    if let Some(summary) = get("summary").filter(|v| v.truthy()) {
        out.push(format!("applied: {}", text_of(summary)?));
    }
    if let Some(reason) = get("reason").filter(|v| v.truthy()) {
        out.push(format!("reason: {}", text_of(reason)?));
    }
    let log = get("log")
        .filter(|v| v.truthy())
        .map_or_else(|| Some("(none)".to_owned()), text_of)?;
    out.push(format!("log: {log}"));
    let failed = jobs::failure(data, now).is_some();
    out.push(format!(
        "unacknowledged failure: {}",
        if failed {
            "yes (mem-settle ack clears it)"
        } else {
            "no"
        }
    ));
    Some(out)
}

fn unreadable(why: &str) -> i32 {
    text_mode::write_stderr(&format!("mem-settle: {why}\n"));
    1
}

/// `cmd_status`.
pub(super) fn show(store: &Path, env: &Env) -> Option<i32> {
    let data = match jobs::read_status(&state_of(store, env)?) {
        Ok(data) => data,
        Err(why) => return Some(unreadable(&why)),
    };
    let out = lines(&data, jobs::now())?;
    for line in out {
        text_mode::write_stdout(&format!("{line}\n"));
    }
    Some(0)
}

/// `cmd_ack`.
pub(super) fn ack(store: &Path, env: &Env) -> Option<i32> {
    let dir = state_of(store, env)?;
    // An unwritable folder is a traceback in Python (`OSError` escapes `cmd_ack`): left to it, before any write.
    match jobs::read_status(&dir) {
        Ok(data) if !data.is_empty() && !files::can_write(&dir) => return None,
        Ok(_) => {}
        Err(why) => return Some(unreadable(&why)),
    }
    if let Err(error) = jobs::ack_state(&dir, jobs::now()) {
        // Only a failure the check above cannot see (a full disk, a race): Python's traceback is not reproduced.
        text_mode::write_stderr(&format!("mem-settle: {}\n", error.text()));
        return Some(1);
    }
    text_mode::write_stdout("acknowledged: the failure line is cleared\n");
    Some(0)
}

#[cfg(test)]
mod tests {
    use super::{ack, lines, show, state_of};
    use mem_core::config::Env;
    use mem_core::py::json::value::{PyValue, parse_value_wide as parse};

    fn read(text: &str) -> Vec<(String, PyValue)> {
        match parse(text).unwrap().unwrap() {
            PyValue::Dict(pairs) => pairs,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_status_is_no_run() {
        assert_eq!(lines(&[], 0.0).unwrap(), ["no settling run yet"]);
    }

    #[test]
    fn a_failed_run_shows_its_reason_and_the_unacknowledged_failure() {
        let data = read(
            r#"{"state": "failed", "started": 0, "cost": 0.0123, "pairs": 2, "reason": "r", "summary": "", "log": "/l", "failure": {"at": 1.5, "reason": "r", "log": "/l"}}"#,
        );
        let out = lines(&data, 10.0).unwrap();
        assert_eq!(
            out[0],
            "last run: never, state failed, cost 0.012 USD, pairs 2"
        );
        assert_eq!(
            out[1..],
            [
                "reason: r",
                "log: /l",
                "unacknowledged failure: yes (mem-settle ack clears it)"
            ]
        );
    }

    #[test]
    fn a_running_status_that_went_stale_shows_as_failed() {
        let data = read(r#"{"state": "running", "started": 5}"#);
        let out = lines(&data, 4000.0).unwrap();
        assert!(out[0].contains("state failed (a run that did not finish)"));
        assert_eq!(
            out.last().unwrap(),
            "unacknowledged failure: yes (mem-settle ack clears it)"
        );
    }

    #[test]
    fn a_list_or_a_text_where_a_number_is_read_is_left_to_python() {
        assert!(lines(&read(r#"{"state": ["x"]}"#), 0.0).is_none());
        assert!(lines(&read(r#"{"started": "soon"}"#), 0.0).is_none());
    }

    #[test]
    fn status_and_ack_say_that_the_status_file_cannot_be_read() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let env = Env::from_pairs([("MEM_DATA", data.to_str().unwrap())]);
        let dir = state_of(temp.path(), &env).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("status.json"), "{").unwrap();
        assert_eq!(show(temp.path(), &env), Some(1));
        assert_eq!(ack(temp.path(), &env), Some(1));
        let kept = std::fs::read_to_string(dir.join("status.json")).unwrap();
        assert_eq!(kept, "{");
    }
}
