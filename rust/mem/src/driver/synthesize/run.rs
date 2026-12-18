//! The run (`topics.run`, `_synthesize`, `_TopicBatch`): which topics, the dry run, the run folder with its log and
//! settings, the topics one after the other under one spend ledger, the history commits around them, the table.

use super::cli::Args;
use super::pipeline::Context;
use super::topic::run_topic;
use crate::driver::env::{self, Package};
use crate::driver::mem_child::{Mem, history_commit};
use crate::driver::{Step, jobs, os};
use mem_core::config::{self, Env};
use mem_core::headless::{NO_COST, mem_child_env};
use mem_core::platform::{executables, text_mode};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError, repr, repr_float};
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::topics::{
    TopicRow, dry_run_line, new_row, table, topics_without_synthesis,
};
use std::fs;
use std::path::{Path, PathBuf};

fn say(text: &str) {
    text_mode::write_stdout(&format!("{text}\n"));
}

fn complain(text: &str) {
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
fn batch(ctx: &Context, root: &Path, topics: &[String], budget: f64) -> Step<(Vec<TopicRow>, f64)> {
    let (mut rows, mut spent, mut unknown) = (Vec::new(), 0.0_f64, false);
    for topic in topics {
        if spent >= budget || unknown {
            rows.push(new_row(topic, "not started: budget"));
            continue;
        }
        ctx.log(&format!("{topic}: start (spent {spent:.3})"))?;
        let row = run_topic(ctx, root, topic, budget - spent)?;
        spent += row.cost;
        ctx.log(&format!("{topic}: {}", row_repr(&row)))?;
        unknown = row.status.contains(NO_COST);
        rows.push(row);
    }
    Ok((rows, spent))
}

/// The run folder, private (`mkdir(mode=0o700, parents=True)`): the sessions' transcripts are private.
fn make_root(env: &Env) -> Step<PathBuf> {
    let state =
        config::state_dir(env).ok_or_else(|| PyError::new("RuntimeError", "no state folder"))?;
    let root = state.join(format!(
        "synthesize-{}-{}",
        jobs::clock("%Y%m%d-%H%M%S")?,
        std::process::id()
    ));
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent).map_err(os(parent))?;
    }
    #[cfg(unix)]
    let builder = {
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    builder.create(&root).map_err(os(&root))?;
    Ok(root)
}

/// `_synthesize`: the exit code of a run.
fn synthesize(
    ctx_of: impl FnOnce(&Path) -> Context,
    root: &Path,
    topics: &[String],
    budget: f64,
) -> Step<i32> {
    let ctx = ctx_of(root);
    say(&format!(
        "mem-synthesize: {} topics ({}), budget {budget:.2} USD, log {}",
        topics.len(),
        topics.join(", "),
        ctx.log.display()
    ));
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
    fs::write(&ctx.settings, jobs::dumps(&settings)).map_err(os(&ctx.settings))?;
    let label = topics.join(", ");
    let log = |text: &str| ctx.log(text);
    history_commit(&ctx.mem(), &format!("mem-synthesize: before {label}"), &log)?;
    let (rows, spent) = batch(&ctx, root, topics, budget)?;
    history_commit(&ctx.mem(), &format!("mem-synthesize: after {label}"), &log)?;
    say(&table(&rows));
    say(&format!(
        "total cost USD {spent:.3}; log {}",
        ctx.log.display()
    ));
    let passed = rows
        .iter()
        .all(|row| row.status.split(',').next() == Some("ok"));
    Ok(i32::from(!passed))
}

/// `topics.run` for the arguments of a call and the store it names: the exit code.
pub(super) fn topics(args: &Args, store: &Path, env: &Env) -> i32 {
    let session_env = mem_child_env(env.vars(), store, &[]);
    let package = env::package_of(env).unwrap_or(Package::Absent);
    let child_env = env::child_env(session_env.clone(), package.parent());
    let Some(mem) = env::sibling_mem() else {
        complain("mem-synthesize: cannot find the mem binary beside this one");
        return 2;
    };
    let mut topics = args.topics.clone();
    if topics.is_empty() {
        let found = Mem {
            exe: &mem,
            store,
            env: &child_env,
        }
        .call(&["curate", "--notes"]);
        match found {
            Ok(done) if done.code == 0 => topics = topics_without_synthesis(&done.stdout),
            Ok(done) => {
                complain(&format!(
                    "mem-synthesize: mem curate --notes failed: {}",
                    py::strip(&done.stderr)
                ));
                return 2;
            }
            Err(error) => return crashed(&error),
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
    let claude = args
        .claude
        .clone()
        .or_else(|| env.get("CLAUDE_CODE_EXECPATH").map(str::to_owned))
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
        .filter(|claude| !claude.is_empty());
    let Some(claude) = claude else {
        complain("mem-synthesize: no claude binary (use --claude, or CLAUDE_CODE_EXECPATH)");
        return 2;
    };
    if args.references {
        complain(
            "mem-synthesize: the reference step is not served by this build yet: pass --no-references (nothing was written)",
        );
        return 2;
    }
    let made = make_root(env).and_then(|root| {
        let ctx = |root: &Path| Context {
            claude,
            store: store.to_owned(),
            env: session_env,
            child_env,
            mem,
            plugin: config::plugin_root(env),
            settings: root.join("settings.json"),
            log: root.join("log.txt"),
        };
        synthesize(ctx, &root, &topics, args.budget)
    });
    made.unwrap_or_else(|error| crashed(&error))
}

/// An error Python lets out of the run: its traceback ends the process with 1.
fn crashed(error: &PyError) -> i32 {
    complain(&format!("mem-synthesize: {}", error.text()));
    1
}
