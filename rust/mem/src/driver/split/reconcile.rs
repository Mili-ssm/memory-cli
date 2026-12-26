//! `reconcile`: settles the intent of an earlier run, or of the apply just attempted, by the group's receipt.

use super::run::Run;
use crate::driver::Stop;
use crate::driver::jobs::truncate_failure;
use crate::driver::{Step, os};
use mem_core::platform::interrupt;
use mem_core::py::{self, PyError};
use mem_core::split_auto::{INTENT_FILE, Receipt, read_intent, receipt_state, status_pending};

const FAILURE_LINE: usize = 300;

/// Recovers a pending split journal, then reads the receipt of `group`; the error is the words of why not.
fn settled_state(run: &Run, group: &str) -> Step<Option<Receipt>> {
    let value_error = |why: String| PyError::new("ValueError", why);
    let status = run.mem(&["--status"])?;
    if status.code != 0 {
        let why = truncate_failure(py::strip(&status.stderr));
        return Err(value_error(format!("--status failed: {why}")).into());
    }
    if status_pending(&status.stdout).map_err(value_error)? {
        let recovered = run.mem(&["--recover"])?;
        if recovered.code != 0 {
            let why = truncate_failure(py::strip(&recovered.stderr));
            return Err(value_error(format!("--recover failed: {why}")).into());
        }
    }
    receipt_state(run.store, group)
        .map_err(value_error)
        .map_err(Stop::from)
}

/// `true` when the intent is resolved and the run may go on; `false` when a failure was recorded (the intent stays) or
/// a committed split ends the run's work.
pub(super) fn reconcile(run: &mut Run) -> Step<bool> {
    let path = run.folder.join(INTENT_FILE);
    let Ok(Some(intent)) = read_intent(&run.folder) else {
        run.fail(&format!(
            "split intent {} is malformed: left in place, resolve it by hand",
            path.display()
        ))?;
        return Ok(false);
    };
    let group = intent.group;
    let state = match settled_state(run, &group) {
        Ok(state) => state,
        Err(stop) if matches!(stop, Stop::Interrupted(_)) || interrupt::requested().is_some() => {
            return Err(stop);
        }
        Err(stop) => {
            let error = stop.error();
            let text = format!("split intent {group} not reconciled: {}", error.message);
            run.fail(&text.chars().take(FAILURE_LINE).collect::<String>())?;
            return Ok(false);
        }
    };
    std::fs::remove_file(&path).map_err(os(&path))?;
    if state == Some(Receipt::Applied) {
        run.committed(&group)?;
        return Ok(false);
    }
    let undone = if state.is_some() { " (undone)" } else { "" };
    run.log(&format!(
        "split intent {group} resolved: not committed{undone}"
    ))?;
    Ok(true)
}
