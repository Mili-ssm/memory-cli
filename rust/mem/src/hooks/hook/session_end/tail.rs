//! `mem hook session-end --tail` (`_tail` of `hooks/session_end.py`), the detached part of the hook: the commit of the
//! store, bounded to `COMMIT_LIMIT` with its whole tree killed past it, then `mem-auto run` and `mem-settle run`
//! started together, each with its flag, and waited for. It reads no standard input, prints nothing and never fails; a
//! start that fails does not stop the other.

use super::super::detached::{self, wait_until};
use mem_core::config::Env;
use mem_core::platform::processes::kill_tree;
use std::process::Child;
use std::time::{Duration, Instant};

/// The bash `timeout 30`.
const COMMIT_LIMIT: Duration = Duration::from_secs(30);
const COMMIT: [&str; 4] = ["history", "commit", "--hook", "--detached"];
/// The flag that asks for a run, its console script and the words after `run --store S`.
const RUNS: [(&str, &str, &[&str]); 2] = [
    ("--auto", "mem-auto", &[]),
    ("--settle", "mem-settle", &["--minutes", "0"]),
];

/// Runs the tail; `words` are those after `--tail`.
pub(super) fn run(env: &Env, words: &[&str]) {
    commit_then_runs(env, words, COMMIT_LIMIT, |entry, args| {
        let target = detached::target(env, entry)?;
        detached::spawn(env, &target, args, None, &[]).ok()
    });
}

fn commit_then_runs(
    env: &Env,
    words: &[&str],
    limit: Duration,
    mut spawn: impl FnMut(Option<&str>, &[&str]) -> Option<Child>,
) {
    if let Some(mut commit) = spawn(None, &COMMIT) {
        end_within(&mut commit, limit);
    }
    let claude = words
        .windows(2)
        .find(|pair| pair[0] == "--claude")
        .map_or("", |pair| pair[1]);
    let store = env.get_exact("MEM_STORE").unwrap_or_default();
    let children: Vec<Child> = RUNS
        .iter()
        .filter(|(flag, ..)| words.contains(flag))
        .filter_map(|(_, script, extra)| {
            let mut args = vec!["run", "--store", store];
            args.extend(*extra);
            if !claude.is_empty() {
                args.extend(["--claude", claude]);
            }
            spawn(Some(script), &args)
        })
        .collect();
    for mut child in children {
        let _ = child.wait();
    }
}

/// Waits `limit` for `child`, then kills its whole tree and gives it a second to end.
fn end_within(child: &mut Child, limit: Duration) {
    if wait_until(child, Instant::now() + limit).is_none() {
        let _ = kill_tree(child, true);
        let _ = wait_until(child, Instant::now() + Duration::from_secs(1));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::commit_then_runs;
    use mem_core::config::Env;
    use mem_core::platform::processes::spawn_detached;
    use std::path::Path;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    fn sh(script: &str, folder: &Path) -> Option<Child> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).current_dir(folder);
        spawn_detached(&mut command).ok()
    }

    #[test]
    fn a_hung_commit_is_killed_with_its_tree_and_the_runs_still_follow() {
        let dir = tempfile::tempdir().expect("temp dir");
        let env = Env::from_pairs([("MEM_STORE", "/s")]);
        let mut calls = Vec::new();
        let started = Instant::now();
        commit_then_runs(
            &env,
            &["--claude", "/c", "--auto", "--settle"],
            Duration::from_millis(300),
            |entry, args| {
                calls.push(format!("{} {}", entry.unwrap_or("mem"), args.join(" ")));
                match entry {
                    // a grandchild that would write its mark if it outlived the kill
                    None => sh("(sleep 1; : > grandchild) & sleep 30", dir.path()),
                    Some("mem-auto") => None,
                    Some(_) => sh("sleep 1; : > settled", dir.path()),
                }
            },
        );
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(
            calls,
            [
                "mem history commit --hook --detached",
                "mem-auto run --store /s --claude /c",
                "mem-settle run --store /s --minutes 0 --claude /c",
            ]
        );
        assert!(dir.path().join("settled").exists(), "the run is waited for");
        assert!(!dir.path().join("grandchild").exists());
    }

    #[test]
    fn a_run_follows_only_its_flag_and_a_trailing_claude_names_nothing() {
        let mut calls = Vec::new();
        commit_then_runs(
            &Env::default(),
            &["--settle", "--claude"],
            Duration::ZERO,
            |entry, args| {
                calls.push(format!("{} {}", entry.unwrap_or("mem"), args.join("|")));
                None
            },
        );
        assert_eq!(
            calls,
            [
                "mem history|commit|--hook|--detached",
                "mem-settle run|--store||--minutes|0",
            ]
        );
    }
}
