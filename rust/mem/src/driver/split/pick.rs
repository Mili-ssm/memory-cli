//! `pick`: the first unambiguous candidate of `mem curate --notes` that was not declined.

use super::run::{Run, said};
use crate::driver::Step;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::split_auto::candidate_lines;

/// The candidate's `--candidate` input; `None` (logged, or a failure) when there is none.
pub(super) fn pick(run: &mut Run) -> Step<Option<PyValue>> {
    let listed = (run.mem_call)(&["curate", "--notes"])?;
    if listed.code != 0 {
        run.fail(&format!("mem curate --notes failed: {}", said(&listed)))?;
        return Ok(None);
    }
    let found = candidate_lines(&listed.stdout);
    if found.is_empty() {
        run.log("no split candidate")?;
        return Ok(None);
    }
    for (part, topic) in &found {
        let skipped = |why: &str| format!("skipped s:{part} {topic}: {why}");
        if found.iter().filter(|(other, _)| other == part).count() > 1 {
            run.log(&skipped("another candidate names the same part"))?;
            continue;
        }
        let data = run.mem(&["--candidate", &format!("s:{part}"), topic])?;
        let info = (data.code == 0)
            .then(|| parse_value(&data.stdout).ok().flatten())
            .flatten()
            .filter(|info| matches!(info, PyValue::Dict(_)));
        let Some(info) = info else {
            run.log(&skipped("no usable candidate input"))?;
            continue;
        };
        if let Some(conflicts) = info.get("conflicts").filter(|value| value.truthy()) {
            let shown = dumps_with(conflicts, Mode::Utf8, Layout::default());
            run.log(&skipped(&format!("conflicts with {shown}")))?;
            continue;
        }
        if run.is_declined(&info)? {
            run.log(&skipped("the checker abstained on this snapshot"))?;
            continue;
        }
        return Ok(Some(info));
    }
    run.log("every split candidate is ambiguous")?;
    Ok(None)
}
