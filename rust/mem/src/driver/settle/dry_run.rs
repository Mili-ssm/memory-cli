//! `mem-settle run --dry-run` (`cmd_dry_run`): says whether a run would start; starts nothing and changes nothing
//! (it makes no folder: the lock is only looked at).

use super::plan::RunPlan;
use super::run::due_check;
use crate::driver::jobs;
use crate::driver::run as kit;
use mem_core::platform::{locks, text_mode};
use mem_core::py::{self, json::value::PyValue};

/// Why a run would not start, or `""` when it would.
fn reason(plan: &RunPlan, due: bool, why: String) -> String {
    let previous = match kit::read_status(&plan.dir) {
        Ok(previous) => previous,
        Err(why) => return why,
    };
    let get = |key: &str| {
        previous
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, v)| v)
    };
    if locks::is_held(&plan.dir.join(jobs::LOCK_NAME)) {
        "a settling run holds the lock".to_owned()
    } else if get("state") == Some(&PyValue::Str("failed".to_owned()))
        && jobs::now() - jobs::number(get("finished").filter(|v| v.truthy())).unwrap_or(0.0)
            <= plan.minutes * 60.0
    {
        "the last run failed less than the minutes ago".to_owned()
    } else if due {
        String::new()
    } else {
        why
    }
}

/// The exit code, or `None` when `mem` cannot run (Python's traceback).
pub(super) fn show(plan: &RunPlan) -> Option<i32> {
    let (due, why) = due_check(plan).ok()?;
    let reason = reason(plan, due, why);
    let claude = plan.claude.as_deref().filter(|c| !c.is_empty());
    text_mode::write_stdout(&format!(
        "minutes: {}; budget: {:.2} USD; claude: {}; {}\n",
        py::repr_float(plan.minutes),
        plan.budget,
        claude.unwrap_or("(none)"),
        if reason.is_empty() {
            "would start".to_owned()
        } else {
            format!("would not start: {reason}")
        }
    ));
    Some(0)
}
