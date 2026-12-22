//! `status` and `ack` (`cmd_status`, `jobs.ack`): the last run as the status file of the pass records it.

use super::NAME;
use crate::driver::jobs;
use mem_core::platform::text_mode::{write_stderr, write_stdout};
use mem_core::py;
use mem_core::py::json::value::PyValue;
use std::path::Path;

const FAILED: i32 = 1;
/// The counts of the fill that make its line worth printing.
const FILL_NEWS: [&str; 5] = [
    "written",
    "refused_code",
    "refused_check",
    "to_triage",
    "stopped",
];

type Status = Vec<(String, PyValue)>;

fn field<'a>(status: &'a Status, key: &str) -> Option<&'a PyValue> {
    status.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// The status file; `Err` is the exit code, its message printed.
fn read(folder: &Path) -> Result<Status, i32> {
    jobs::read_status(folder).map_err(|why| fail(&format!("the status cannot be read: {}", why.0)))
}

fn fail(message: &str) -> i32 {
    write_stderr(&format!("{NAME}: {message}\n"));
    FAILED
}

/// `str(value or default)`.
fn shown(value: Option<&PyValue>, default: &str) -> String {
    value
        .filter(|found| found.truthy())
        .map_or_else(|| default.to_owned(), PyValue::to_text)
}

/// Whether a `running` status is that of a killed run.
fn stale(status: &Status, now: f64) -> bool {
    let started = field(status, "started").filter(|value| !matches!(value, PyValue::Str(_)));
    field(status, "state").and_then(PyValue::as_text) == Some("running")
        && jobs::number(started).is_some_and(|at| now - at > jobs::STALE_RUNNING_SECONDS)
}

/// `float(data.get("cost") or 0)`.
fn cost(status: &Status) -> Option<f64> {
    match field(status, "cost").filter(|value| value.truthy()) {
        None => Some(0.0),
        Some(PyValue::Str(text)) => py::float(text),
        found => jobs::number(found),
    }
}

/// The line about the last fill, when it did something.
fn fill_line(fill: &PyValue) -> Result<Option<String>, &'static str> {
    if !FILL_NEWS
        .iter()
        .any(|key| fill.get(key).is_some_and(PyValue::truthy))
    {
        return Ok(None);
    }
    let count = |key: &str| match fill.get(key).filter(|value| value.truthy()) {
        None => Ok(0),
        Some(value) => value.as_int().ok_or("a fill count that is no integer"),
    };
    let refused = count("refused_code")?.saturating_add(count("refused_check")?);
    let stopped = fill
        .get("stopped")
        .filter(|value| value.truthy())
        .map_or_else(String::new, |why| format!(", stopped: {}", why.to_text()));
    Ok(Some(format!(
        "last fill: {} written, {refused} refused, {} to triage{stopped}",
        shown(fill.get("written"), "0"),
        shown(fill.get("to_triage"), "0"),
    )))
}

fn lines(status: &Status, now: f64) -> Result<Vec<String>, &'static str> {
    let state = if stale(status, now) {
        "failed (a run that did not finish)".to_owned()
    } else {
        field(status, "state").map_or_else(|| "?".to_owned(), PyValue::to_text)
    };
    let cost = cost(status).ok_or("a cost that is no number")?;
    let mut out = vec![format!("last run: state {state}, cost {cost:.3} USD")];
    if let Some(failure) = jobs::failure(status, now) {
        let reason = failure
            .get("reason")
            .map_or_else(|| "None".to_owned(), PyValue::to_text);
        out.push(format!(
            "unacknowledged failure: {reason} ({NAME} ack clears it)"
        ));
    }
    if let Some(fill @ PyValue::Dict(_)) = field(status, "fill") {
        out.extend(fill_line(fill)?);
    }
    out.push(format!("log: {}", shown(field(status, "log"), "(none)")));
    Ok(out)
}

pub(super) fn show(folder: &Path) -> i32 {
    let status = match read(folder) {
        Ok(status) => status,
        Err(code) => return code,
    };
    if status.is_empty() {
        write_stdout("no corroboration run yet\n");
        return 0;
    }
    match lines(&status, jobs::now()) {
        Ok(lines) => {
            for line in lines {
                write_stdout(&format!("{line}\n"));
            }
            0
        }
        Err(why) => fail(&format!("the status cannot be read: {why}")),
    }
}

/// `jobs.ack`: the failure line dropped, a stale `running` closed.
pub(super) fn ack(folder: &Path) -> i32 {
    let status = match read(folder) {
        Ok(status) => status,
        Err(code) => return code,
    };
    if !status.is_empty() {
        let mut changes = vec![("failure", PyValue::Null)];
        if stale(&status, jobs::now()) {
            changes.push(("state", PyValue::Str("failed".to_owned())));
        }
        if let Err(error) = jobs::save_status(folder, changes, false) {
            return fail(&error.text());
        }
    }
    write_stdout("acknowledged: the failure line is cleared\n");
    0
}

#[cfg(test)]
mod tests {
    use super::{Status, lines};
    use mem_core::py::json::value::{PyValue, parse_value};

    fn status(text: &str) -> Status {
        match parse_value(text) {
            Ok(Some(PyValue::Dict(pairs))) => pairs,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_stale_run_and_a_fill_are_told() {
        let data = status(
            r#"{"state": "running", "started": 1, "cost": "0.5",
                "fill": {"written": 2, "refused_code": 1, "refused_check": 1, "stopped": "budget"}}"#,
        );
        assert_eq!(
            lines(&data, 10_000.0).unwrap(),
            [
                "last run: state failed (a run that did not finish), cost 0.500 USD",
                "unacknowledged failure: the run did not finish (mem-corroborate ack clears it)",
                "last fill: 2 written, 2 refused, 0 to triage, stopped: budget",
                "log: (none)",
            ]
        );
        assert!(lines(&status(r#"{"cost": "x"}"#), 0.0).is_err());
    }
}
