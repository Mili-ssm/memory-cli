//! `mem-integrate run --dry-run` (`cmd_dry_run`): what a run would do; starts no session and changes nothing.

use super::{Child, NAME, Places};
use mem_core::config::Env;
use mem_core::integrate::plan::{Candidate, candidates_of, place_input_size};
use mem_core::integrate::state::read_done;
use mem_core::platform::locks;
use mem_core::platform::text_mode::{write_stderr, write_stdout};
use mem_core::py;
use mem_core::py::json::value::{PyValue, parse_value};

const DEFAULT_BUDGET: f64 = 0.50;
const FAILURE_CUT: usize = 150;
const CHARS_PER_TOKEN: usize = 4;
const LOCK_NAME: &str = "run.lock";

/// `budget_of`: the text as a budget in USD, a finite number above 0, else the default.
pub(super) fn budget_of(text: Option<&str>) -> f64 {
    text.and_then(py::float)
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

pub(super) fn command(places: &Places, env: &Env, budget: Option<&str>) -> i32 {
    let Some(child) = Child::of(env, places.store) else {
        return 2;
    };
    let found = match child
        .mem(places.store)
        .call(&["synthesis", "integrate", "--candidates"])
    {
        Ok(done) => done,
        Err(error) => {
            write_stderr(&format!("{NAME}: {}\n", error.text()));
            return 1;
        }
    };
    let data = (found.code == 0)
        .then(|| parse_value(&found.stdout).ok().flatten())
        .flatten()
        .filter(|data| matches!(data, PyValue::List(_)));
    let Some(data) = data else {
        let said = if found.stderr.is_empty() {
            &found.stdout
        } else {
            &found.stderr
        };
        let said: String = py::strip(said).chars().take(FAILURE_CUT).collect();
        write_stdout(&format!("{NAME}: no candidates: {said}\n"));
        return 0;
    };
    let (done, candidates) = match (read_done(&places.folder), candidates_of(&data)) {
        (Ok(done), Ok(candidates)) => (done, candidates),
        (Err(why), _) => return refused(&why.0),
        (_, Err(why)) => return refused(&why),
    };
    for cand in &candidates {
        let notes: Vec<_> = cand
            .notes
            .iter()
            .filter(|n| !done.is_done(&n.handle, &n.digest))
            .cloned()
            .collect();
        if !notes.is_empty() {
            let shown = Candidate {
                notes,
                ..cand.clone()
            };
            write_stdout(&format!(
                "{}: {} notes, 2 sessions (place, check), place input about {} tokens\n",
                cand.synthesis,
                shown.notes.len(),
                place_input_size(&shown) / CHARS_PER_TOKEN
            ));
        }
    }
    if locks::is_held(&places.auto.join(LOCK_NAME)) {
        write_stdout("would not start: a run holds the lock\n");
    }
    write_stdout(&format!(
        "budget: {:.2} USD per run; nothing was started or changed\n",
        budget_of(budget)
    ));
    0
}

/// Something Python reads and this port cannot (or a candidate of a shape Python dies on): nothing is printed of it.
fn refused(why: &str) -> i32 {
    write_stderr(&format!("{NAME}: {why}\n"));
    1
}

#[cfg(test)]
mod tests {
    use super::budget_of;

    #[test]
    fn a_budget_is_a_finite_number_above_zero_else_the_default() {
        assert!((budget_of(Some("2")) - 2.0).abs() < f64::EPSILON);
        for odd in [None, Some("0"), Some("-1"), Some("inf"), Some("x")] {
            assert!((budget_of(odd) - 0.5).abs() < f64::EPSILON, "{odd:?}");
        }
    }
}
