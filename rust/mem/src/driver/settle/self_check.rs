//! `mem-settle run --self-check` (`entry/settle.py::self_check`): no model. In a temporary folder it proves, on this
//! driver's own code, the budget rules, `mem init`, the run lock, that a run with the lock taken or with nothing new
//! starts nothing, the private mode of the state folder, `mem settle log` and that the session's tool list holds no
//! `Bash`. The environment is built here and passed on, never set in the process.

use super::cli::{Args, DEFAULT_BUDGET};
use super::plan::{self, RunPlan};
use super::run;
use crate::driver::env;
use crate::driver::env::Package;
use crate::driver::jobs;
use crate::driver::mem_child::Mem;
use mem_core::config::Env;
use mem_core::headless;
use mem_core::platform::text_mode;
use mem_core::platform::{locks, modes};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};

/// `PRIVATE_MODE`: what the state folder must have (a no-op test on Windows, as `modes.has_mode`).
const PRIVATE_MODE: u32 = 0o700;

/// The first check that failed.
type Check = Result<(), &'static str>;

/// The four folders the check puts its data under, by variable.
const FOLDERS: [(&str, &str); 4] = [
    ("MEM_DATA", "data"),
    ("XDG_DATA_HOME", "share"),
    ("MEM_PROJECT", "project"),
    ("XDG_CONFIG_HOME", "cfg"),
];

/// `self_check`'s `os.environ` after its overrides: the four folders under `tmp`, no `MEM_MEMORIES`.
fn check_env(mut vars: HashMap<String, String>, tmp: &Path) -> HashMap<String, String> {
    for (name, folder) in FOLDERS {
        vars.insert(
            name.to_owned(),
            tmp.join(folder).to_string_lossy().into_owned(),
        );
    }
    vars.remove("MEM_MEMORIES");
    vars
}

/// `budget_of`: a number above 0, else the default.
fn budget_rules_hold() -> bool {
    let given = |budget: Option<f64>| {
        Args {
            budget,
            ..Args::default()
        }
        .budget()
    };
    (given(None) - DEFAULT_BUDGET).abs() < f64::EPSILON
        && (given(Some(0.6)) - 0.6).abs() < f64::EPSILON
        && (given(Some(0.0)) - DEFAULT_BUDGET).abs() < f64::EPSILON
}

/// `_check_tools`: no allowed tool is `Bash`, `Bash` is refused, and every allowed one is a `Read`, `Write` or `Edit`
/// rule on the `w` folder of `tmp`.
fn tools_hold_no_bash(cmd: &[String], tmp: &Path) -> bool {
    let at = |flag: &str| cmd.iter().position(|arg| arg == flag);
    let (Some(allowed_at), Some(refused_at)) = (at("--allowedTools"), at("--disallowedTools"))
    else {
        return false;
    };
    let (allowed, refused) = (
        cmd.get(allowed_at + 1..refused_at),
        cmd.get(refused_at + 1..),
    );
    let (Some(allowed), Some(refused)) = (allowed, refused) else {
        return false;
    };
    let work = format!("{}/w", headless::permission_path(tmp));
    !allowed.iter().any(|tool| tool.starts_with("Bash"))
        && refused.iter().any(|tool| tool == "Bash")
        && allowed.iter().all(|tool| {
            ["Read(", "Write(", "Edit("]
                .iter()
                .any(|kind| tool.starts_with(kind))
                && tool.contains(&work)
        })
}

/// `not state.status().get("state")`: the status file names no state.
fn no_state(dir: &Path) -> bool {
    jobs::read_status(dir).is_ok_and(|status| {
        status
            .iter()
            .all(|(name, value)| name != "state" || !value.truthy())
    })
}

/// `mem init STORE` as a child of the check's environment.
fn init_store(plan: &RunPlan, store: &Path, env: &HashMap<String, String>) -> Check {
    let done = Command::new(&plan.mem)
        .arg("init")
        .arg(store)
        .stdin(Stdio::null())
        .env_clear()
        .envs(env)
        .output();
    match done {
        Ok(done) if done.status.success() => Ok(()),
        _ => Err("mem init"),
    }
}

/// The lock: taken once, refused to a second taker, and a run that finds it held starts nothing. Returns with the
/// lock released.
fn lock_holds(plan: &RunPlan) -> Check {
    let held = jobs::take_lock(&plan.dir)
        .ok()
        .flatten()
        .ok_or("the run lock")?;
    let second_refused = matches!(jobs::take_lock(&plan.dir), Ok(None));
    let started = run::start(plan) != 0 || !no_state(&plan.dir);
    locks::release(held);
    if !second_refused {
        return Err("a second taker of the run lock was not refused");
    }
    if started {
        return Err("a run started while the lock was held");
    }
    Ok(())
}

/// The checks after the environment is built, in Python's order.
fn checks(plan: &RunPlan, package: &Package, vars: &HashMap<String, String>, tmp: &Path) -> Check {
    let store = &plan.store;
    if !budget_rules_hold() {
        return Err("the budget rules");
    }
    let child_env = env::child_env(vars.clone(), package.parent());
    init_store(plan, store, &child_env)?;
    lock_holds(plan)?;
    if !modes::has_mode(&plan.dir, PRIVATE_MODE).unwrap_or(false) {
        return Err("the state folder is not private");
    }
    if run::start(plan) != 0 || !no_state(&plan.dir) {
        return Err("a run with nothing new started");
    }
    std::fs::create_dir_all(store.join("memories")).map_err(|_| "the memories folder")?;
    let log = Mem {
        exe: &plan.mem,
        store,
        env: &child_env,
    };
    if log
        .call(&["settle", "log"])
        .map_or(true, |done| done.code != 0)
    {
        return Err("mem settle log");
    }
    let work = tmp.join("w");
    let session = run::session_for(plan, &work, "brief", &tmp.join("s.json"));
    if !tools_hold_no_bash(&headless::command(&session), tmp) {
        return Err("the tool list of the session");
    }
    Ok(())
}

/// The exit code once every check ran in a temporary folder, or `None` for what Python must answer (an installation
/// this port cannot read, no folder to work in, a state it cannot read): nothing is left behind then. `vars` is the
/// process environment (`os.environ`) and `env` the same as the call reads it; the installation is decided before
/// the folder is made, and what needs the folder's path (the state folder, the lock, the brief) after it, with the
/// folder removed before the hand-over.
pub(super) fn answer(env: &Env, vars: HashMap<String, String>) -> Option<i32> {
    let package = env::package_of(env)?;
    let tmp = tempfile::Builder::new()
        .prefix("mem-settle-check-")
        .tempdir()
        .ok()?;
    let vars = check_env(vars, tmp.path());
    let env = Env::from_vars(
        cfg!(windows),
        vars.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    let args = Args {
        claude: Some("/nonexistent".to_owned()),
        minutes: Some(0.0),
        ..Args::default()
    };
    let plan = plan::run_plan_with(
        &tmp.path().join("store"),
        &args,
        &env,
        vars.clone(),
        &package,
        false,
    )?;
    Some(match checks(&plan, &package, &vars, tmp.path()) {
        Ok(()) => {
            text_mode::write_stdout("self-check passed\n");
            0
        }
        Err(failed) => {
            text_mode::write_stderr(&format!("mem-settle: self-check failed: {failed}\n"));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{budget_rules_hold, check_env, no_state, tools_hold_no_bash};
    use mem_core::headless::permission_path;
    use std::path::Path;

    fn cmd(allowed: &[&str], refused: &[&str]) -> Vec<String> {
        let mut out = vec!["claude".to_owned(), "--allowedTools".to_owned()];
        out.extend(allowed.iter().map(|t| (*t).to_owned()));
        out.push("--disallowedTools".to_owned());
        out.extend(refused.iter().map(|t| (*t).to_owned()));
        out
    }

    #[test]
    fn the_environment_is_the_process_one_with_four_folders_and_no_memories_folder() {
        let tmp = Path::new("/t");
        let vars = [("HOME", "/h"), ("MEM_MEMORIES", "/m"), ("MEM_DATA", "/x")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        let env = check_env(vars, tmp);
        assert_eq!(env["HOME"], "/h");
        assert!(!env.contains_key("MEM_MEMORIES"));
        for (name, folder) in super::FOLDERS {
            assert_eq!(Path::new(&env[name]), tmp.join(folder), "{name}");
        }
    }

    #[test]
    fn the_budget_rules_of_python_hold() {
        assert!(budget_rules_hold());
    }

    #[test]
    fn the_tool_list_may_not_hold_bash() {
        let tmp = tempfile::tempdir().unwrap();
        let rule = |kind: &str| format!("{kind}({}/w/**)", permission_path(tmp.path()));
        let (read, write) = (rule("Read"), rule("Write"));
        let good = cmd(&[&read, &write], &["Bash", "WebFetch"]);
        assert!(tools_hold_no_bash(&good, tmp.path()));
        for (name, bad) in [
            ("Bash allowed", cmd(&[&read, "Bash(mem *)"], &["Bash"])),
            ("Bash not refused", cmd(&[&read], &["WebFetch"])),
            ("a rule elsewhere", cmd(&["Read(//etc/**)"], &["Bash"])),
            ("a tool that is no file rule", cmd(&["WebFetch"], &["Bash"])),
            ("no flags", vec!["claude".to_owned()]),
        ] {
            assert!(!tools_hold_no_bash(&bad, tmp.path()), "{name}");
        }
    }

    #[test]
    fn a_status_with_a_state_is_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(no_state(dir.path()), "no status file");
        std::fs::write(
            dir.path().join("status.json"),
            "{\"state\": \"\", \"cost\": 1}",
        )
        .unwrap();
        assert!(no_state(dir.path()), "an empty state is no state");
        std::fs::write(dir.path().join("status.json"), "{\"state\": \"ok\"}").unwrap();
        assert!(!no_state(dir.path()));
    }
}
