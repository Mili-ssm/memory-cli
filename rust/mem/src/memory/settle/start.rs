//! The settle run a global write may start (`settle.state.maybe_start`), after the write answered.

use mem::driver::start_entry;
use mem_core::config::Env;
use mem_core::platform::sandbox;
use mem_core::py;
use mem_core::session::settle::{Request, Subcommand, settle};
use std::path::Path;

/// `settle.state.DEFAULT_MINUTES`.
const DEFAULT_MINUTES: f64 = 30.0;

/// `settle.state.minutes_of`: a number from 0, else the default.
fn minutes_of(value: Option<&str>) -> f64 {
    value
        .and_then(py::float)
        .filter(|minutes| *minutes >= 0.0)
        .unwrap_or(DEFAULT_MINUTES)
}

/// The arguments of the run.
fn run_args(minutes: f64, store: Option<&str>, claude: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "run".to_owned(),
        "--minutes".to_owned(),
        py::repr_float(minutes),
    ];
    for (option, value) in [("--store", store), ("--claude", claude)] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            args.extend([option.to_owned(), value.to_owned()]);
        }
    }
    args
}

/// Starts `mem-settle run` detached when `mem settle due` would say one is due. Never says anything: a state that
/// cannot be read or a start that fails leaves the write's answer as it was.
pub(crate) fn if_due(env: &Env, store: Option<&Path>, today: &str) {
    let minutes = minutes_of(env.get("MEM_SETTLE_MINUTES"));
    let due = settle(&Request {
        env,
        store,
        cwd: Path::new("."),
        today,
        sandboxed: sandbox::active(env),
        now: super::wall_clock(),
        subcommand: Subcommand::Due { minutes },
    });
    if !matches!(due, mem_core::memories::Outcome::Done { code: 0, .. }) {
        return;
    }
    // a store path that is not text cannot be passed on as this binary passes arguments
    let Ok(store) = store.map(|folder| folder.to_str().ok_or(())).transpose() else {
        return;
    };
    let args = run_args(minutes, store, env.get("MEM_SETTLE_CLAUDE"));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let vars = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    start_entry("mem-settle", &args, vars);
}

#[cfg(test)]
mod tests {
    use super::{minutes_of, run_args};

    #[test]
    fn the_minutes_are_printed_as_python_prints_them() {
        for (given, printed) in [
            (None, "30.0"),
            (Some("0"), "0.0"),
            (Some(" 1_0 "), "10.0"),
            (Some("-1"), "30.0"),
            (Some("nan"), "30.0"),
            (Some("soon"), "30.0"),
            (Some("inf"), "inf"),
        ] {
            assert_eq!(
                run_args(minutes_of(given), None, None)[2],
                printed,
                "{given:?}"
            );
        }
    }

    #[test]
    fn an_empty_claude_is_not_passed_on() {
        assert_eq!(
            run_args(5.0, Some("/s"), Some("")),
            ["run", "--minutes", "5.0", "--store", "/s"]
        );
    }
}
