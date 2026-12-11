//! Mirrors `memory_cli/commands/memory/listing.py` (`cmd_memories`).
//!
//! `mem memories`, native for the exact spellings of `--project NAME | --global | --all`, `--kind KIND`, `--dead`,
//! `--names`, `--pretty`, `--full`, `--limit N` and `--offset N`, each at most once. Everything else (`--quarantine`,
//! `--pretty` with `--full`, which wraps to the terminal width, an `=` form, an abbreviation, `--help`, a parse
//! error) goes to `mem-py` unchanged, and so does a project that is not registered.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{KINDS, MemoriesCall, MemoriesOptions, Shape, Which, memories};
use mem_core::platform::sandbox;
use std::ffi::OsString;

/// A count as argparse reads it for `--limit` and `--offset`: plain ASCII digits, small enough not to overflow.
fn count(text: &str) -> Option<usize> {
    (!text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// What the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<MemoriesOptions> {
    let mut options = MemoriesOptions {
        which: Which::Project,
        kind: None,
        dead: false,
        shape: Shape::default(),
        limit: None,
        offset: 0,
    };
    let (mut scoped, mut offset_seen) = (false, false);
    let mut words = rest.iter().map(|word| word.to_str());
    while let Some(word) = words.next() {
        let flag = |on: &mut bool| (!std::mem::replace(on, true)).then_some(());
        match word? {
            "--dead" => flag(&mut options.dead)?,
            "--names" => flag(&mut options.shape.names)?,
            "--pretty" => flag(&mut options.shape.pretty)?,
            "--full" => flag(&mut options.shape.full)?,
            "--global" | "--all" if !scoped => {
                scoped = true;
                options.which = if word? == "--all" {
                    Which::All
                } else {
                    Which::Global
                };
            }
            "--project" if !scoped => {
                scoped = true;
                options.which = Which::Named(words.next()??.to_owned());
                if matches!(&options.which, Which::Named(name) if name.starts_with('-') || name.is_empty())
                {
                    return None;
                }
            }
            "--kind" if options.kind.is_none() => {
                options.kind =
                    Some(words.next()??.to_owned()).filter(|k| KINDS.contains(&k.as_str()));
                options.kind.as_ref()?;
            }
            "--limit" if options.limit.is_none() => options.limit = Some(count(words.next()??)?),
            "--offset" if !offset_seen => {
                offset_seen = true;
                options.offset = count(words.next()??)?;
            }
            _ => return None,
        }
    }
    (!(options.shape.pretty && options.shape.full)).then_some(options)
}

/// Runs `mem memories` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["memories"]).or_defer()?;
    let options = parse(rest).or_defer()?;
    let env = Env::from_process();
    // `--project NAME` is off in a sandboxed session (`sandbox_refusal`, once the line is parsed)
    if let Which::Named(name) = &options.which
        && let Err(done) = cli::sandbox_gate(&env, "memories", &[("project", name)])
    {
        return done;
    }
    let root = config::resolve_store(root_arg, &env).ok().or_defer()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok().or_defer()?;
    let today = config::today(&env);
    let call = MemoriesCall {
        env: &env,
        sandboxed: sandbox::active(&env),
        cwd: &cwd,
        store,
        today: &today,
        options: &options,
    };
    cli::answer(memories(&call))
}

#[cfg(test)]
mod tests;
