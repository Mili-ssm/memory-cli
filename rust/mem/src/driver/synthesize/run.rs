//! The run (`topics.run`, `_synthesize`, `_TopicBatch`): which topics, the dry run, the run folder with its log and
//! settings, the topics one after the other under one spend ledger, the history commits around them, the table.

use super::cli::Args;
use super::pipeline::Context;
use super::topic::run_topic;
use crate::driver::Stop;
use crate::driver::env::{self, Package};
use crate::driver::mem_child::{Mem, history_commit};
use crate::driver::paths::{make_dirs, make_private_dir};
use crate::driver::start;
use crate::driver::{Step, jobs, os};
use mem_core::config::{self, Env};
use mem_core::headless::{NO_COST, mem_child_env};
use mem_core::platform::{interrupt, text_mode};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError, repr, repr_float};
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::topics::{
    TopicRow, dry_run_line, new_row, table, topics_without_synthesis,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn say(text: &str) {
    text_mode::write_stdout(&format!("{text}\n"));
}

pub(super) fn complain(text: &str) {
    text_mode::write_stderr(&format!("{text}\n"));
}

/// A row as Python's `repr` of its dict shows it in the log.
fn row_repr(row: &TopicRow) -> String {
    let mem_check = match row.mem_check {
        MemCheck::NotRun => "'-'".to_owned(),
        MemCheck::Exit(code) => code.to_string(),
    };
    format!(
        "{{'topic': {}, 'parts': {}, 'attached': {}, 'fixed': {}, 'deleted': {}, 'reverted': {}, 'refs': {}, \
         'refs_refused': {}, 'refs_none': {}, 'mem_check': {mem_check}, 'cost': {}, 'status': {}}}",
        repr(&row.topic),
        row.parts,
        row.attached,
        row.fixed,
        row.deleted,
        row.reverted,
        row.refs,
        row.refs_refused,
        row.refs_none,
        repr_float(row.cost),
        repr(&row.status),
    )
}

/// The topics, one after the other, with the budget they share (`_TopicBatch`).
pub(super) fn batch(
    ctx: &Context,
    root: &Path,
    topics: &[String],
    (budget, references): (f64, bool),
    rows: &mut Vec<TopicRow>,
) -> Step<f64> {
    let (mut spent, mut unknown) = (0.0_f64, false);
    for topic in topics {
        if spent >= budget || unknown {
            rows.push(new_row(topic, "not started: budget"));
            continue;
        }
        ctx.log(&format!("{topic}: start (spent {spent:.3})"))?;
        let row = run_topic(ctx, root, topic, (budget - spent, references))?;
        spent += row.cost;
        ctx.log(&format!("{topic}: {}", row_repr(&row)))?;
        unknown = row.status.contains(NO_COST);
        rows.push(row);
    }
    Ok(spent)
}

/// Whether `name` is a run folder of this driver: `synthesize-` or `backfill-`, then `YYYYmmdd-HHMMSS-`.
fn is_run_folder(name: &str) -> bool {
    ["synthesize-", "backfill-"]
        .iter()
        .filter_map(|prefix| name.strip_prefix(prefix))
        .any(|rest| {
            rest.len() > 16
                && rest.bytes().take(16).enumerate().all(|(at, byte)| {
                    if at == 8 || at == 15 {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit()
                    }
                })
        })
}

/// The run folders of earlier runs in `state` older than [`jobs::KEEP_SECONDS`] go; called before the folder of a new
/// run is made.
pub(super) fn prune_old_runs(state: &Path, now: f64) {
    jobs::prune_named_older(state, now, jobs::KEEP_SECONDS, is_run_folder);
}

/// The run folder, private (`mkdir(mode=0o700, parents=True)`): the sessions' transcripts are private.
fn make_root(env: &Env) -> Step<PathBuf> {
    let state =
        config::state_dir(env).ok_or_else(|| PyError::new("RuntimeError", "no state folder"))?;
    prune_old_runs(&state, jobs::now());
    let root = state.join(format!(
        "synthesize-{}-{}",
        jobs::clock("%Y%m%d-%H%M%S")?,
        std::process::id()
    ));
    if let Some(parent) = root.parent() {
        make_dirs(parent)?;
    }
    make_private_dir(&root)?;
    Ok(root)
}

/// `settings.json` of a run: the store, and no hook of a session may commit or start a run.
pub(super) fn write_settings(ctx: &Context) -> Step<()> {
    let settings = PyValue::Dict(vec![
        (
            "pluginConfigs".to_owned(),
            PyValue::Dict(vec![(
                "memory".to_owned(),
                PyValue::Dict(vec![(
                    "options".to_owned(),
                    PyValue::Dict(vec![(
                        "store".to_owned(),
                        PyValue::Str(ctx.store.to_string_lossy().into_owned()),
                    )]),
                )]),
            )]),
        ),
        ("disableAllHooks".to_owned(), PyValue::Bool(true)),
    ]);
    fs::write(&ctx.settings, jobs::dumps(&settings))
        .map_err(os(&ctx.settings))
        .map_err(Stop::from)
}

/// `_synthesize`: the exit code of a run. `out` takes what the run prints.
pub(super) fn synthesize(
    ctx: &Context,
    root: &Path,
    topics: &[String],
    (budget, references): (f64, bool),
    out: &dyn Fn(&str) -> Step<()>,
    rows: &mut Vec<TopicRow>,
) -> Step<i32> {
    out(&format!(
        "mem-synthesize: {} topics ({}), budget {budget:.2} USD, log {}",
        topics.len(),
        topics.join(", "),
        ctx.log.display()
    ))?;
    write_settings(ctx)?;
    let label = topics.join(", ");
    let log = |text: &str| ctx.log(text);
    history_commit(&ctx.mem(), &format!("mem-synthesize: before {label}"), &log)?;
    let spent = batch(ctx, root, topics, (budget, references), rows)?;
    history_commit(&ctx.mem(), &format!("mem-synthesize: after {label}"), &log)?;
    out(&table(rows))?;
    out(&format!(
        "total cost USD {spent:.3}; log {}",
        ctx.log.display()
    ))?;
    let passed = rows
        .iter()
        .all(|row| row.status.split(',').next() == Some("ok"));
    Ok(i32::from(!passed))
}

/// What a run needs of the environment: the environment of the sessions, the one of the `mem` calls, the binary.
pub(super) struct Setup {
    session_env: HashMap<String, String>,
    child_env: HashMap<String, String>,
    mem: PathBuf,
}

impl Setup {
    /// `None` (the message printed) when the `mem` binary is not beside this one.
    pub(super) fn of(env: &Env, store: &Path) -> Option<Self> {
        let session_env = mem_child_env(env.vars(), store, &[]);
        let package = env::package_of(env).unwrap_or(Package::Absent);
        let child_env = env::child_env(session_env.clone(), package.parent());
        let Some(mem) = env::sibling_mem() else {
            complain("mem-synthesize: cannot find the mem binary beside this one");
            return None;
        };
        Some(Self {
            session_env,
            child_env,
            mem,
        })
    }

    fn mem<'a>(&'a self, store: &'a Path) -> Mem<'a> {
        Mem {
            exe: &self.mem,
            store,
            env: &self.child_env,
        }
    }

    /// The context of a run whose folder is `root`.
    pub(super) fn context(
        &self,
        claude: String,
        store: &Path,
        env: &Env,
        (root, done_file): (&Path, &Path),
    ) -> Context {
        Context {
            claude,
            store: store.to_owned(),
            env: self.session_env.clone(),
            child_env: self.child_env.clone(),
            mem: self.mem.clone(),
            plugin: config::plugin_root(env),
            settings: root.join("settings.json"),
            log: root.join("log.txt"),
            done_file: done_file.to_owned(),
        }
    }
}

/// `topics.run` for the arguments of a call and the store it names: the exit code.
pub(super) fn topics(args: &Args, store: &Path, env: &Env) -> i32 {
    if args.dry_run && !args.topics.is_empty() {
        // nothing to ask `mem`: an installation without it can still say what a run would cost
        say(&dry_run_line(&args.topics, args.budget, args.references));
        return 0;
    }
    let Some(setup) = Setup::of(env, store) else {
        return 2;
    };
    let mut topics = args.topics.clone();
    if topics.is_empty() {
        match setup.mem(store).call(&["curate", "--notes"]) {
            Ok(done) if done.code == 0 => topics = topics_without_synthesis(&done.stdout),
            Ok(done) => {
                complain(&format!(
                    "mem-synthesize: mem curate --notes failed: {}",
                    py::strip(&done.stderr)
                ));
                return 2;
            }
            Err(error) => return crashed(&error.error()),
        }
    }
    if topics.is_empty() {
        say("mem-synthesize: no topic without a synthesis");
        return 0;
    }
    if args.dry_run {
        say(&dry_run_line(&topics, args.budget, args.references));
        return 0;
    }
    let Some(claude) = start::claude_of(args.claude.as_deref(), env) else {
        complain(&format!("mem-synthesize: {}", start::NO_CLAUDE));
        return 2;
    };
    interrupt::install();
    let made = make_root(env).and_then(|root| {
        let done_file =
            config::state_dir(env).map_or_else(PathBuf::new, |dir| dir.join("backfill-done.json"));
        let ctx = setup.context(claude, store, env, (&root, &done_file));
        let out = |text: &str| {
            say(text);
            Ok(())
        };
        let limits = (args.budget, args.references);
        synthesize(&ctx, &root, &topics, limits, &out, &mut Vec::new())
    });
    made.unwrap_or_else(|error| ended(&error))
}

/// The exit code of a run that raised: the signal's when an interrupt ended it (one line, no failure), else Python's
/// traceback exit 1.
pub(super) fn ended(stop: &Stop) -> i32 {
    match interrupt::requested() {
        Some(signal) => {
            complain(&format!(
                "mem-synthesize: interrupted by {}",
                interrupt::name(signal)
            ));
            interrupt::exit_code(signal)
        }
        None => crashed(&stop.error()),
    }
}

/// An error Python lets out of the run: its traceback ends the process with 1.
pub(super) fn crashed(error: &PyError) -> i32 {
    complain(&format!("mem-synthesize: {}", error.text()));
    1
}

#[cfg(test)]
mod tests {
    use super::{make_root, prune_old_runs};
    use crate::driver::jobs;
    use mem_core::config::{self, Env};
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    /// `folder`, made and last modified `days` ago.
    fn aged(folder: &Path, days: u64) {
        fs::create_dir_all(folder).expect("made");
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_BACKUP_SEMANTICS: the only way to open a folder
            options.write(true).custom_flags(0x0200_0000);
        }
        let then = SystemTime::now() - Duration::from_secs(days * 86_400);
        options
            .open(folder)
            .and_then(|open| open.set_modified(then))
            .expect("aged");
    }

    #[test]
    fn a_new_run_deletes_only_the_old_run_folders() {
        let home = tempfile::tempdir().expect("a folder");
        let text = home.path().to_string_lossy().into_owned();
        let names = ["HOME", "USERPROFILE", "LOCALAPPDATA"];
        let env = Env::from_pairs(names.map(|name| (name, text.as_str())));
        let state = config::state_dir(&env).expect("a state folder");
        let old = [
            "synthesize-20200101-000000-1",
            "backfill-20200101-000000-abcdefgh",
        ];
        let kept = ["settle", "synthesize-notes", "backfill-20200101"];
        for name in old.iter().chain(&kept) {
            aged(&state.join(name), 31);
        }
        let recent = state.join("synthesize-20200101-000000-2");
        aged(&recent, 29);
        let outside = home.path().join("outside");
        aged(&outside, 31);
        let link = state.join("synthesize-20200101-000000-3");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, &link).is_ok();

        let new = make_root(&env).expect("a run folder");
        for name in old {
            assert!(!state.join(name).exists(), "{name}");
        }
        for name in kept {
            assert!(state.join(name).is_dir(), "{name}");
        }
        assert!(recent.is_dir() && new.is_dir() && outside.is_dir());
        assert!(!linked || link.is_symlink());

        aged(&state.join(old[0]), 31);
        let backfill = super::super::backfill::make_root(&state).expect("a run folder");
        assert!(!state.join(old[0]).exists() && backfill.is_dir());
        prune_old_runs(&state, jobs::now());
        assert!(new.is_dir() && backfill.is_dir());
    }
}
