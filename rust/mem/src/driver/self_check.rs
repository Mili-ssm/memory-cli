//! `mem-<driver> --self-check`: does this installation work here? One answer for every driver: no model, no network,
//! nothing left behind, and the caller's store and state are not touched. A line per check, then `self-check passed`
//! and exit 0, or `self-check failed: WHY` and exit 1. What the drivers decide is unit-tested, not checked here.

use super::env::{self, Package, check_env};
use super::mem_child::{self, Child, Limits};
use super::{jobs, run, start};
use mem_core::config::Env;
use mem_core::memories::search::{Bases, shown_path};
use mem_core::platform::{executables, files, locks, modes, text_mode};
use std::collections::HashMap;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

/// How long a program the check starts may take.
const LIMIT: Duration = Duration::from_secs(60);
const DIR_MODE: u32 = 0o700;

/// What a check found, or why it failed and, where that is not obvious, what to do.
type Check = Result<String, String>;

/// What `program args` printed, run in `dir`.
fn output_of(program: &Path, args: &[&str], vars: &HashMap<String, String>, dir: &Path) -> Check {
    let cmd: Vec<String> = std::iter::once(program.to_string_lossy().into_owned())
        .chain(args.iter().map(|each| (*each).to_owned()))
        .collect();
    let child = Child {
        cmd: &cmd,
        cwd: dir,
        env: vars,
        input: None,
    };
    match mem_child::run(&child, &Limits::within(LIMIT), &|_| {}, sleep) {
        Ok(done) if done.code == 0 => Ok(done.stdout),
        Ok(done) => Err(format!("exit {}: {}", done.code, done.stderr.trim())),
        Err(mem_child::NotRun::Failed(_, why)) => Err(why),
        Err(mem_child::NotRun::Interrupted) => Err("interrupted".to_owned()),
    }
}

/// `printed` is what `mem protocol` says of the version `wanted`.
fn same_version(printed: &str, wanted: &str) -> Result<(), String> {
    let found = serde_json::from_str::<serde_json::Value>(printed)
        .ok()
        .and_then(|line| line["version"].as_str().map(str::to_owned));
    match found {
        Some(found) if found == wanted => Ok(()),
        found => Err(format!(
            "the `mem` beside this program is version {}, this program {wanted}: reinstall memory-cli",
            found.as_deref().unwrap_or("unknown")
        )),
    }
}

/// The `mem` beside this program is of its version and makes a store.
fn mem_works(mem: Option<&Path>, vars: &HashMap<String, String>, tmp: &Path) -> Check {
    let mem = mem.ok_or("no `mem` beside this program: reinstall memory-cli")?;
    let printed = output_of(mem, &["protocol"], vars, tmp)
        .map_err(|why| format!("the `mem` beside this program does not start: {why}"))?;
    let version = mem_core::version();
    same_version(&printed, version)?;
    let store = tmp.join("store").to_string_lossy().into_owned();
    output_of(mem, &["init", &store], vars, tmp).map_err(|why| format!("mem init: {why}"))?;
    Ok(format!("mem {version} starts and makes a store"))
}

/// A private folder can be made at `dir` and the run lock in it is taken, seen as held and released.
fn lock_works(dir: &Path) -> Check {
    files::private_dir(dir).map_err(|error| format!("a private folder: {error}"))?;
    if !modes::has_mode(dir, DIR_MODE).unwrap_or(false) {
        return Err("a private folder cannot be made: its mode is not 0700".to_owned());
    }
    let take = || jobs::take_lock(dir).map_err(|error| error.text());
    let held = take()?.ok_or("the run lock cannot be taken")?;
    let lock = dir.join(jobs::LOCK_NAME);
    if take()?.is_some() || !locks::is_held(&lock) {
        return Err("the held run lock is not seen as held".to_owned());
    }
    drop(held);
    if locks::is_held(&lock) {
        return Err("the run lock is not released".to_owned());
    }
    Ok("a private folder and the run lock".to_owned())
}

/// The settings file of a session turns the hooks off.
fn settings_work(path: &Path) -> Check {
    run::write_settings(path, Vec::new())
        .map_err(|error| format!("a session's settings file: {error}"))?;
    if !run::hooks_are_off(path) {
        return Err("a session's settings file leaves the hooks on".to_owned());
    }
    Ok("a session's settings turn the hooks off".to_owned())
}

/// `git` is on `path` and starts.
fn git_works(path: &str, vars: &HashMap<String, String>, tmp: &Path) -> Check {
    let git = executables::resolve("git", Some(path), false).ok_or(
        "git is not in an absolute PATH entry: install git, the background runs commit with it",
    )?;
    let printed = output_of(Path::new(&git), &["--version"], vars, tmp)
        .map_err(|why| format!("git does not start: {why}"))?;
    Ok(printed.trim().to_owned())
}

/// Where `claude` is: never a failure, because only the runs that start a session need it, and it is not started.
fn claude_line(env: &Env) -> String {
    let bases = Bases {
        project: None,
        store: None,
        home: env
            .get("HOME")
            .or_else(|| env.get("USERPROFILE"))
            .map(Path::new),
    };
    let Some(claude) = start::claude_of(None, env) else {
        return format!("claude: not found, {}", start::NO_CLAUDE);
    };
    let shown = shown_path(Path::new(&claude), &bases);
    if executables::is_executable(Path::new(&claude)) {
        format!("claude: found at {shown}")
    } else {
        format!("claude: {shown} is not a program here; check MEM_CLAUDE and CLAUDE_CODE_EXECPATH")
    }
}

fn say(line: &str) {
    text_mode::write_stdout(&format!("{line}\n"));
}

/// Every check in the empty folder `tmp`, a line for each that passed.
fn checks(env: &Env, tmp: &Path) -> Result<(), String> {
    let package = env::package_of(env).unwrap_or(Package::Absent);
    let vars = env::child_env(check_env(env.vars().clone(), tmp), package.parent());
    let passed = |found: String| say(&format!("ok: {found}"));
    passed(mem_works(env::sibling_mem().as_deref(), &vars, tmp)?);
    passed(lock_works(&tmp.join("private"))?);
    passed(settings_work(&tmp.join("settings.json"))?);
    passed(git_works(env.get_exact("PATH").unwrap_or(""), &vars, tmp)?);
    say(&claude_line(env));
    Ok(())
}

/// `--self-check`: the exit code.
pub(crate) fn command(env: &Env) -> i32 {
    let outcome = tempfile::Builder::new()
        .prefix("mem-self-check-")
        .tempdir()
        .map_err(|error| format!("no temporary folder: {error}"))
        .and_then(|tmp| checks(env, tmp.path()));
    match outcome {
        Ok(()) => {
            say("self-check passed");
            0
        }
        Err(why) => {
            say(&format!("self-check failed: {why}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{claude_line, git_works, lock_works, mem_works, same_version, settings_work};
    use mem_core::config::Env;
    use std::collections::HashMap;

    #[test]
    fn a_claude_that_is_set_and_missing_is_not_called_found() {
        let line = claude_line(&Env::from_pairs([("MEM_CLAUDE", "/nonexistent/claude")]));
        assert!(
            line.contains("not a program") && !line.contains("found"),
            "{line}"
        );
        let line = claude_line(&Env::from_pairs([("PATH", "")]));
        assert!(line.contains("not found"), "{line}");
    }

    #[test]
    fn each_check_fails_when_what_it_asks_for_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let vars = HashMap::new();
        let none = mem_works(None, &vars, tmp.path()).unwrap_err();
        assert!(none.contains("no `mem`"), "{none}");
        let gone = mem_works(Some(&tmp.path().join("mem")), &vars, tmp.path()).unwrap_err();
        assert!(gone.contains("does not start"), "{gone}");
        let file = tmp.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(lock_works(&file.join("state")).is_err());
        assert!(settings_work(&file.join("settings.json")).is_err());
        let no_git = git_works("", &vars, tmp.path()).unwrap_err();
        assert!(no_git.contains("install git"), "{no_git}");
    }

    #[test]
    fn a_private_folder_its_lock_and_the_settings_work() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(lock_works(&tmp.path().join("state")).is_ok());
        assert!(settings_work(&tmp.path().join("settings.json")).is_ok());
    }

    #[test]
    fn a_mem_of_another_version_is_named() {
        assert_eq!(same_version("{\"version\": \"1.0.0\"}", "1.0.0"), Ok(()));
        for printed in ["{\"version\": \"0.0.1\"}", "usage: mem"] {
            let why = same_version(printed, "1.0.0").unwrap_err();
            assert!(why.contains("reinstall"), "{why}");
        }
    }
}
