//! Mirrors `memory_cli/commands/curate.py` (`cmd_curate`).
//!
//! `mem curate apply --safe [--from FILE]` (`-` or none: standard input) reads the action lines and runs the merges
//! of equal claims and the attaches the part's `Sources:` line justifies (`mem_core::memories::apply_safe`,
//! `mem_core::notes::judge_attach`); a file Python reads differently and a note or part this port does not judge
//! go to `mem-py` before anything is written.
//!
//! `mem curate`, native for `[--root ROOT] curate` with any of `--project`, `--global`, `--notes` and `--done`, each at
//! most once: the read-only curation queue (`mem_core::memories::curate`, its project synthesis blocks `mem_core::notes::project_curation_block`), the pass record (`--done`) and the notes
//! queue (`mem_core::notes::curate_notes`; Python looks at `--notes` before the scope and `--done`, so they do not
//! change it). `--new-since EPOCH` counts the files written since a time: the global memories and the notes of the
//! store whose file time is after the epoch and after the local midnight that follows the last pass over the global
//! folder, except a note whose current text is what `mem synthesis integrate` last wrote (the digests of the store's
//! `.curation-log`, `mem_core::notes::integrate_stamps`). A log that is not UTF-8 or whose undo marker
//! names its entry as a list or an object is refused (Python ends in a traceback), naming the log. What `--new-since`
//! still leaves to `mem-py`: an integrate log with a number past the float range or an undo marker naming its entry as
//! a truth value or zero, a state file of the data folder only Python's json reads, a last pass day at the end of the date range
//! (no day after it) or whose local midnight the time zone repeats or skips. A `--done`
//! commit leaves to `mem-py` what `history commit` does (no git, a name that is not text, a store path pathlib prints
//! differently, a sync Python must answer) and a curation log with a number past the float range. So do the rest
//! of the command (`apply`, `--safe`, `--from`, an `=` form, an abbreviation, `--help`, a parse error) and a queue
//! this port does not word like Python.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use crate::stdin;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::{
    CurateAttach, CurateCall, CurateOnly, Outcome, apply_safe, curate, curate_done, memory_files,
    parse_actions,
};
use mem_core::notes::{
    AttachRequest, BadLog, Stamps, attach_note, check, curate_notes, discover_notes,
    integrate_stamps, judge_attach, project_curation_block,
};
use mem_core::platform::file_journal::sha256_hex;
use mem_core::platform::sandbox;
use mem_core::py;
use mem_core::store_history::point::Commit;
use std::ffi::OsString;
use std::path::{Component, Path};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// What the words ask for.
#[derive(Debug, PartialEq)]
enum Form {
    Queue(CurateOnly),
    Notes,
    /// `--done`, for the scopes given.
    Done(CurateOnly),
    /// `--new-since EPOCH` (which wins over everything but `apply`), with the epoch.
    NewSince(f64),
}

/// The scope the flags name, `None` when both are given (argparse refuses that).
fn scope(project: bool, global: bool) -> Option<CurateOnly> {
    match (project, global) {
        (false, false) => Some(CurateOnly::Both),
        (true, false) => Some(CurateOnly::Project),
        (false, true) => Some(CurateOnly::Global),
        (true, true) => None,
    }
}

/// The form the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Form> {
    let (mut project, mut global, mut notes, mut done) = (false, false, false, false);
    let mut new_since: Option<f64> = None;
    let mut words = rest.iter().map(|word| word.to_str());
    while let Some(word) = words.next() {
        let on = match word? {
            "--project" => &mut project,
            "--global" => &mut global,
            "--notes" => &mut notes,
            "--done" => &mut done,
            // without `apply` these two say nothing
            "--safe" => continue,
            "--from" => {
                words.next()??;
                continue;
            }
            "--new-since" => {
                let epoch = words.next()??;
                let value = py::float(epoch)?;
                if new_since.replace(value).is_some() {
                    return None;
                }
                continue;
            }
            _ => return None,
        };
        if std::mem::replace(on, true) {
            return None;
        }
    }
    let only = scope(project, global)?;
    Some(if let Some(epoch) = new_since {
        Form::NewSince(epoch)
    } else if notes {
        Form::Notes
    } else if done {
        Form::Done(only)
    } else {
        Form::Queue(only)
    })
}

/// `apply`, with `--safe` and `--from FILE` (`-` or none: standard input), each at most once; `None` for any other
/// shape. `--global` merges only global memories; the other flags of the queue are taken and change nothing.
#[derive(Debug, PartialEq)]
struct Apply<'a> {
    safe: bool,
    global: bool,
    from: Option<&'a str>,
}

fn parse_apply(rest: &[OsString]) -> Option<Apply<'_>> {
    let (mut apply, mut safe, mut global, mut from) = (false, false, false, None);
    let mut words = rest.iter().map(|word| word.to_str());
    while let Some(word) = words.next() {
        match word? {
            "apply" if !apply => apply = true,
            "--safe" if !safe => safe = true,
            "--from" if from.is_none() => {
                let value = words.next()??;
                from = Some(value);
            }
            "--global" => global = true,
            "--project" | "--notes" | "--done" => {}
            "--new-since" => {
                words.next()??;
            }
            _ => return None,
        }
    }
    apply.then_some(Apply { safe, global, from })
}

/// The action lines as Python reads them: the file (UTF-8 whatever the locale) or standard input. The inner `Err` is
/// the refusal message for a file that cannot be read (Python's status 2).
fn action_text(from: Option<&str>) -> Result<String, String> {
    if let Some(path) = from.filter(|path| *path != "-") {
        return std::fs::read(path)
            .map_err(|error| files::io_error(Path::new(path), &error).message)
            .and_then(|bytes| {
                String::from_utf8(bytes).map_err(|error| {
                    format!(
                        "{path} is not UTF-8 text (invalid byte at offset {})",
                        error.utf8_error().valid_up_to()
                    )
                })
            });
    }
    stdin::read_all()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(stdin::native_lines)
        .ok_or_else(|| "standard input cannot be read as UTF-8 text".to_owned())
}

/// The notes side of `attach` lines.
struct Notes<'a> {
    env: &'a Env,
    store: Option<&'a Path>,
    cwd: Option<&'a Path>,
}

impl CurateAttach for Notes<'_> {
    fn judge(&self, note: &str, target: &str) -> Result<Option<String>, Outcome> {
        judge_attach(self.store, note, target)
    }

    fn run(&self, note: &str, target: &str) -> Outcome {
        attach_note(&AttachRequest {
            env: self.env,
            store: self.store,
            cwd: self.cwd,
            note,
            target,
        })
    }
}

/// `_curate_apply`: the action lines from the file or standard input, then each run when it is provably safe.
fn apply(env: &Env, root: Option<&Path>, asked: &Apply) -> Handled {
    if !asked.safe {
        let message = "mem: curate apply runs only with --safe: there is no unsafe mode.\n";
        return Ok(cli::finish(b"", message.as_bytes(), 2));
    }
    let text = match action_text(asked.from) {
        Ok(text) => text,
        Err(why) => return Ok(cli::finish(b"", format!("mem: {why}\n").as_bytes(), 2)),
    };
    let actions = match parse_actions(&text) {
        Ok(actions) => actions,
        Err(why) => return Ok(cli::finish(b"", format!("mem: {why}\n").as_bytes(), 2)),
    };
    let cwd = cli::current_dir()?;
    let today = config::today(env);
    let call = CurateCall {
        env,
        cwd: &cwd,
        store: root.filter(|folder| folder.is_dir()),
        only: if asked.global {
            CurateOnly::Global
        } else {
            CurateOnly::Both
        },
        today: &today,
        sandboxed: sandbox::active(env),
    };
    let notes = Notes {
        env,
        store: call.store,
        cwd: Some(&cwd),
    };
    cli::answer(apply_safe(&call, &notes, &actions))
}

/// Runs `mem curate` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["curate"]).or_not_mine()?;
    if let Some(asked) = parse_apply(rest) {
        let env = Env::from_process();
        let root = cli::resolve_store(root_arg, &env)?;
        return apply(&env, root.as_deref(), &asked);
    }
    let form = parse(rest).or_unparsed(&["curate"], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let (only, writes) = match form {
        Form::Queue(only) => (only, false),
        Form::Done(only) => (only, true),
        Form::NewSince(epoch) => return new_since(&env, root.as_deref(), epoch),
        Form::Notes => {
            let Some(root) = root else {
                return Ok(cli::refuse("curate --notes needs a store"));
            };
            return cli::answer(curate_notes(&root));
        }
    };
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = CurateCall {
        env: &env,
        cwd: &cwd,
        store,
        only,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    let commit = Commit {
        judge: &judge,
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
        started: Instant::now(),
    };
    cli::answer(if writes {
        curate_done(&call, &commit)
    } else {
        curate(&call, &|root, memory| {
            Ok(project_curation_block(&env, &cwd, root, memory))
        })
    })
}

/// `invalid_changed`'s `check(store)`: the paths with a problem now; `None` when the store cannot be judged.
fn judge(root: &Path) -> Option<Vec<String>> {
    let found = check(root).ok()?;
    Some(found.into_iter().map(|problem| problem.path).collect())
}

/// The refusal of a curation log that cannot be read, naming it.
fn bad_log(store: &Path, what: &str, code: i32) -> i32 {
    let message = format!("mem: {}: {what}\n", store.join(".curation-log").display());
    cli::finish(b"", message.as_bytes(), code)
}

/// `_curate_new_since`: how many global memories and notes were written after the epoch and after the last pass.
fn new_since(env: &Env, root: Option<&Path>, epoch: f64) -> Handled {
    let store = root.filter(|folder| folder.is_dir());
    let stamps = match store {
        Some(store) => match integrate_stamps(store) {
            Ok(stamps) => stamps,
            Err(BadLog::Python(why)) => return Ok(bad_log(store, why, 2)),
            Err(BadLog::Broken(what)) => return Ok(bad_log(store, what, 1)),
        },
        None => Stamps::default(),
    };
    let cwd = cli::current_dir()?;
    let today = config::today(env);
    let call = CurateCall {
        env,
        cwd: &cwd,
        store,
        only: CurateOnly::Global,
        today: &today,
        sandboxed: sandbox::active(env),
    };
    let found = match memory_files(&call, &config::local_zone()) {
        Ok(found) => found,
        Err(outcome) => return cli::answer(outcome),
    };
    let cutoff = found.after_pass.filter(|at| *at > epoch).unwrap_or(epoch);
    let mut paths = found.paths;
    if let Some(store) = store {
        paths.extend(
            discover_notes(store)
                .iter()
                .filter(|note| note.error.is_none())
                .map(|note| store.join(&note.rel)),
        );
    }
    let count = paths
        .iter()
        .filter(|path| written_after(path, cutoff) && !written_by_integrate(path, store, &stamps))
        .count();
    Ok(cli::finish(format!("{count}\n").as_bytes(), b"", 0))
}

/// `_written_by_integrate`: the file's current text is what `mem synthesis integrate` last wrote. A file that cannot
/// be read there is not counted either (Python's `OSError` ends the file's turn).
fn written_by_integrate(path: &Path, store: Option<&Path>, stamps: &Stamps) -> bool {
    let digest = store
        .and_then(|store| relative_to(path, store))
        .and_then(|parts| stamps.digest(&parts.join("/")));
    let Some(digest) = digest else { return false };
    match std::fs::read(path) {
        Ok(bytes) => sha256_hex(&bytes) == digest,
        Err(_) => true,
    }
}

/// `path.relative_to(store)` as the names of its parts, or `None` when the path is not under the store. Like
/// pathlib, a `.` part counts for nothing on either side.
fn relative_to<'a>(path: &'a Path, store: &'a Path) -> Option<Vec<&'a str>> {
    let names = |path: &'a Path| -> Vec<&'a std::ffi::OsStr> {
        path.components()
            .filter(|part| !matches!(part, Component::CurDir))
            .map(Component::as_os_str)
            .collect()
    };
    let (path_parts, store_parts) = (names(path), names(store));
    let rel = path_parts.strip_prefix(store_parts.as_slice())?;
    rel.iter().map(|part| part.to_str()).collect()
}

/// `path.stat().st_mtime > cutoff`; a file that cannot be read is not counted.
fn written_after(path: &Path, cutoff: f64) -> bool {
    let Ok(modified) = std::fs::metadata(path).and_then(|meta| meta.modified()) else {
        return false;
    };
    let Ok(since) = modified.duration_since(UNIX_EPOCH) else {
        return false;
    };
    #[allow(
        clippy::cast_precision_loss,
        reason = "CPython builds st_mtime as the double sec + nsec * 1e-9"
    )]
    let seconds = since.as_secs() as f64 + f64::from(since.subsec_nanos()) * 1e-9;
    seconds > cutoff
}

#[cfg(test)]
mod tests {
    use super::{Form, parse};
    use crate::cli::argv;
    use mem_core::memories::CurateOnly;

    #[test]
    fn the_flags_in_any_order_pick_one_form() {
        let form = |words: &[&str]| parse(&argv(words));
        assert_eq!(form(&[]), Some(Form::Queue(CurateOnly::Both)));
        assert_eq!(form(&["--project"]), Some(Form::Queue(CurateOnly::Project)));
        assert_eq!(form(&["--global"]), Some(Form::Queue(CurateOnly::Global)));
        assert_eq!(form(&["--done"]), Some(Form::Done(CurateOnly::Both)));
        assert_eq!(
            form(&["--project", "--done"]),
            Some(Form::Done(CurateOnly::Project))
        );
        assert_eq!(
            form(&["--done", "--global"]),
            Some(Form::Done(CurateOnly::Global))
        );
        // `--notes` is looked at before the scope and `--done`; `--new-since` before `--notes`
        for notes in [
            vec!["--notes"],
            vec!["--done", "--notes"],
            vec!["--notes", "--project"],
            vec!["--global", "--notes", "--done"],
        ] {
            assert_eq!(form(&notes), Some(Form::Notes), "{notes:?}");
        }
        for since in [
            vec!["--new-since", "0"],
            vec!["--done", "--new-since", "1.5"],
            vec!["--notes", "--new-since", "1e3", "--project"],
        ] {
            assert!(matches!(form(&since), Some(Form::NewSince(_))), "{since:?}");
        }
    }

    #[test]
    fn everything_else_is_left_to_the_classifier() {
        for other in [
            vec!["--done", "--done"],
            vec!["--project", "--global"],
            vec!["--notes", "--global", "--project"],
            vec!["--notes", "--notes"],
            vec!["--new-since"],
            vec!["--new-since", "abc"],
            vec!["--new-since", "0", "--new-since", "1"],
            vec!["--new-since", "0", "--project", "--global"],
            vec!["--new-since=0"],
            vec!["apply"],
            vec!["--proj"],
            vec!["--project=1"],
            vec!["--all"],
        ] {
            assert_eq!(parse(&argv(&other)), None, "{other:?}");
        }
    }
}

#[cfg(test)]
mod apply_tests {
    use super::{Apply, parse_apply};
    use crate::cli::argv;

    #[test]
    fn apply_takes_safe_and_from_once_each_in_any_order() {
        let plain = Apply {
            safe: false,
            global: false,
            from: None,
        };
        assert_eq!(parse_apply(&argv(&["apply"])), Some(plain));
        assert_eq!(
            parse_apply(&argv(&["--from", "-", "apply", "--safe"])),
            Some(Apply {
                safe: true,
                global: false,
                from: Some("-")
            })
        );
        assert_eq!(
            parse_apply(&argv(&["--global", "apply", "--new-since", "0", "--safe"])),
            Some(Apply {
                safe: true,
                global: true,
                from: None
            })
        );
        for other in [
            vec![],
            vec!["--safe"],
            vec!["apply", "apply"],
            vec!["apply", "--safe", "--safe"],
            vec!["apply", "--from"],
            vec!["apply", "--from", "a", "--from", "b"],
            vec!["apply", "--from=a"],
            vec!["apply", "--new-since"],
        ] {
            assert_eq!(parse_apply(&argv(&other)), None, "{other:?}");
        }
    }
}
