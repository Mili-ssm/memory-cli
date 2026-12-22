//! `mem-synthesize --self-check` (`synthesize/cli.py::self_check`): no model, no network. In a temporary folder it
//! proves, on this driver's own code, the parsers, the dry-run lines, the scope guard (against a real store and the
//! `mem` beside this binary) and the budget rule of a run. Python also starts a fake `claude` script for a whole run;
//! a shipped binary has no interpreter to run one, so in its place a run whose budget is spent must start no session and
//! mark every topic "not started: budget". What the fake run proves (a stopped topic, the closing commit) is in the
//! parity tests. The environment is built here and
//! passed on, never set in the process; no signal handler is installed.

use super::guard::guard;
use super::run::{Setup, batch};
use crate::driver::env::{self, check_env};
use crate::driver::mem_child::{self, Mem};
use mem_core::config::Env;
use mem_core::headless::mem_child_env;
use mem_core::platform::text_mode;
use mem_core::synthesize::sections::split_parts;
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::topics::{
    TopicRow, attach_lines, dry_run_line, new_row, table, topics_without_synthesis,
};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

/// The first check that failed.
type Check = Result<(), &'static str>;

fn holds(ok: bool, what: &'static str) -> Check {
    ok.then_some(()).ok_or(what)
}

/// `_check_parsers`: what is read from `mem curate --notes`, from the writer's answer, the session's environment
/// and the table.
fn parsers_hold() -> Check {
    let curate = "2 memories seen several times\n  foo\n\ntopics with 8 notes or more and no synthesis (mem synthesis new)\n  alpha-beta  26 notes\n  gamma  9 notes\nnotes to unify\n  delta  4 notes\n";
    holds(
        topics_without_synthesis(curate) == ["alpha-beta", "gamma"],
        "the topics read from mem curate --notes",
    )?;
    let answer = "Slug: x\nATTACH\nknowledge/a/b.md\ts:x#part-one\nknowledge/a/c.md  s:x#bad\nliterature/z.md\ts:x#p\n";
    holds(
        attach_lines(answer) == [("knowledge/a/b.md".to_owned(), "s:x#part-one".to_owned())],
        "the attach lines of the writer's answer",
    )?;
    let base = HashMap::from([(
        "PATH".to_owned(),
        ["/bin", "/h/.claude/plugins/cache/p/bin", "/usr/bin"].join(if cfg!(windows) {
            ";"
        } else {
            ":"
        }),
    )]);
    let session = mem_child_env(&base, Path::new("/x"), &[]);
    holds(
        session
            .get("PATH")
            .is_some_and(|path| !path.contains("/plugins/cache/"))
            && session.get("MEM_STORE").map(String::as_str) == Some("/x"),
        "the environment of a session",
    )?;
    let row = TopicRow {
        parts: 5,
        attached: 7,
        fixed: 2,
        deleted: 1,
        refs: 4,
        mem_check: MemCheck::Exit(0),
        cost: 0.31,
        ..new_row("t", "ok")
    };
    let table = table(&[row]);
    holds(
        table
            .lines()
            .nth(1)
            .is_some_and(|line| line.split_whitespace().take(3).eq(["t", "5", "7"])),
        "the table of a run",
    )
}

/// `_check_dry_runs`: the estimate with and without the reference step.
fn dry_runs_hold() -> Check {
    let topics = ["one".to_owned(), "two".to_owned()];
    let with = dry_run_line(&topics, 3.0, true);
    let without = dry_run_line(&topics, 3.0, false);
    holds(
        with.contains("2 topics") && with.contains("1.10 USD") && with.contains("reference step"),
        "the dry-run line with references",
    )?;
    holds(
        without.contains("1.00 USD") && without.contains("no reference step"),
        "the dry-run line without references",
    )
}

/// The text of the part `name` of a synthesis.
fn part(parts: &[(String, String)], name: &str) -> String {
    parts
        .iter()
        .find(|(each, _)| each == name)
        .map(|(_, text)| text.trim().to_owned())
        .unwrap_or_default()
}

/// `_check_guard`: a fixer that edits two parts while its report lists one: the other is put back, as one undoable
/// step, and a call that changed nothing finds nothing.
fn guard_holds(mem: &Mem, store: &Path) -> Check {
    let call = |args: &[&str], input: Option<&str>| {
        mem.call_with(args, input)
            .ok()
            .filter(|done| done.code == 0)
    };
    let new = [
        "synthesis",
        "new",
        "--title",
        "Demo",
        "--topics",
        "notes",
        "--slug",
        "demo",
        "--summary-file",
        "-",
    ];
    call(&new, Some("Summary.\n")).ok_or("mem synthesis new")?;
    for heading in ["Alpha", "Beta"] {
        let add = [
            "synthesis",
            "add",
            "s:demo",
            "--section",
            heading,
            "--body-file",
            "-",
        ];
        let body = format!(
            "{heading} text one. Second sentence here.\n\nSources: experience 2026-11-17\n"
        );
        call(&add, Some(&body)).ok_or("mem synthesis add")?;
    }
    let demo = store.join("syntheses").join("demo.md");
    let read = || fs::read_to_string(&demo).map_err(|_| "the synthesis file");
    let before = read()?;
    let edited = before
        .replace("Alpha text one.", "Alpha fixed.")
        .replace("Second sentence here.", "Cut.");
    fs::write(&demo, &edited).map_err(|_| "the synthesis file")?;
    let found = guard(mem, "demo", (&before, &edited), &["alpha".to_owned()])
        .map_err(|_| "the scope guard")?;
    holds(
        found.violations == ["beta"] && found.reverted == ["beta"] && found.repeated.is_none(),
        "the scope guard names and puts back the part outside the report",
    )?;
    let (now, was) = (split_parts(&read()?), split_parts(&before));
    holds(
        part(&now, "beta") == part(&was, "beta") && part(&now, "alpha").contains("Alpha fixed."),
        "the part put back and the part reported",
    )?;
    let checked = mem.call(&["check"]).map_err(|_| "mem check")?;
    holds(
        checked.code == 0 && !checked.stdout.contains("demo.md"),
        "mem check on the guarded synthesis",
    )?;
    call(&["restore", "s:demo"], None).ok_or("the put-back is not one undoable step")?;
    let untouched = guard(mem, "demo", (&before, &before), &[]).map_err(|_| "the scope guard")?;
    holds(
        untouched.violations.is_empty(),
        "the guard on an unchanged text",
    )
}

/// The stand-in for `_check_fake_run`: a run whose budget is spent starts no session (the `claude` named does not
/// exist, so one would fail) and marks every topic as not started.
fn spent_budget_starts_nothing(setup: &Setup, store: &Path, env: &Env, tmp: &Path) -> Check {
    let ctx = setup.context(
        "/nonexistent".to_owned(),
        store,
        env,
        (tmp, &tmp.join("done.json")),
    );
    let topics = ["one".to_owned(), "two".to_owned()];
    let mut rows = Vec::new();
    let spent = batch(&ctx, tmp, &topics, (0.0, true), &mut rows).map_err(|_| "the budget")?;
    holds(
        spent.abs() < f64::EPSILON
            && rows.len() == 2
            && rows.iter().all(|row| row.status == "not started: budget"),
        "a run whose budget is spent starts nothing",
    )?;
    holds(
        !tmp.join("log.txt").exists(),
        "a run whose budget is spent writes no log line",
    )
}

/// The checks after the environment is built, in Python's order.
fn checks(setup: &Setup, env: &Env, vars: &HashMap<String, String>, tmp: &Path) -> Check {
    parsers_hold()?;
    let store = tmp.join("store");
    let child = env::child_env(
        vars.clone(),
        env::package_of(env).as_ref().and_then(env::Package::parent),
    );
    let exe = env::sibling_mem().ok_or("the mem binary beside this one")?;
    holds(mem_child::init_store(&exe, &store, &child), "mem init")?;
    let mem = Mem {
        exe: &exe,
        store: &store,
        env: &child,
    };
    let history = mem.call(&["history", "init"]).ok();
    holds(
        history.is_some_and(|done| done.code == 0),
        "mem history init",
    )?;
    dry_runs_hold()?;
    guard_holds(&mem, &store)?;
    spent_budget_starts_nothing(setup, &store, env, tmp)
}

/// The exit code once every check ran in a temporary folder, or `None` for what Python must answer (an installation
/// this port cannot read, no folder to work in): nothing is left behind then. `vars` is the process environment.
pub(super) fn answer(env: &Env, vars: HashMap<String, String>) -> Option<i32> {
    env::package_of(env)?;
    let tmp = tempfile::Builder::new()
        .prefix("mem-synthesize-check-")
        .tempdir()
        .ok()?;
    let vars = check_env(vars, tmp.path());
    let env = Env::from_vars(
        cfg!(windows),
        vars.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    let outcome = match Setup::of(&env, &tmp.path().join("store")) {
        Some(setup) => checks(&setup, &env, &vars, tmp.path()),
        None => Err("the mem binary beside this one"),
    };
    Some(match outcome {
        Ok(()) => {
            text_mode::write_stdout("self-check passed\n");
            0
        }
        Err(failed) => {
            text_mode::write_stderr(&format!("mem-synthesize: self-check failed: {failed}\n"));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{dry_runs_hold, parsers_hold, part};

    #[test]
    fn the_parsers_and_the_dry_run_lines_of_python_hold() {
        assert_eq!(parsers_hold(), Ok(()));
        assert_eq!(dry_runs_hold(), Ok(()));
    }

    #[test]
    fn a_part_is_found_by_name_and_trimmed() {
        let parts = [("alpha".to_owned(), "\nA text\n".to_owned())];
        assert_eq!(part(&parts, "alpha"), "A text");
        assert_eq!(part(&parts, "beta"), "");
    }
}
