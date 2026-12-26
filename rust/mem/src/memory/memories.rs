//! Mirrors `memory_cli/commands/memory/listing.py` (`cmd_memories`).
//!
//! `mem memories`, native for the exact spellings of `--project NAME | --global | --all`, `--kind KIND`, `--dead`,
//! `--names`, `--quarantine`, `--pretty`, `--full`, `--limit N` and `--offset N`, each at most once. Everything else
//! (an `=` form, an abbreviation, `--help`, a parse error) goes to `mem-py` unchanged, and so does a project name that is not ASCII or whose links the store holds in a form
//! Python reports a problem about. A project that is registered, or linked by slug or alias, is read here; one that is
//! neither is refused in Python's words. `--pretty --full` wraps claims to the terminal width: `COLUMNS`, else 100 when stdout is not a
//! terminal; a terminal is Python's to measure.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{KINDS, MemoriesCall, MemoriesOptions, Shape, Which, memories};
use mem_core::platform::{sandbox, terminal};
use mem_core::py;
use std::ffi::OsString;

/// A count for `--limit` and `--offset`: plain ASCII digits (`cli::canonical` rewrites other spellings), the largest
/// number when it is beyond `usize`.
fn count(text: &str) -> Option<usize> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().unwrap_or(usize::MAX))
}

/// What the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<MemoriesOptions> {
    let mut options = MemoriesOptions {
        which: Which::Project,
        kind: None,
        dead: false,
        quarantine: false,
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
            "--quarantine" => flag(&mut options.quarantine)?,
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
    Some(options)
}

/// `shutil.get_terminal_size((100, 24)).columns`: a positive `COLUMNS`, else the `measured` terminal, else 100.
fn columns(env: &Env, measured: impl FnOnce() -> Option<usize>) -> usize {
    env.get("COLUMNS")
        .and_then(py::int::int)
        .filter(|width| *width > 0)
        .map(|width| usize::try_from(width).unwrap_or(usize::MAX))
        .or_else(measured)
        .unwrap_or(100)
}

/// Runs `mem memories` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["memories"]).or_not_mine()?;
    let options = parse(rest).or_unparsed(&["memories"], rest)?;
    let env = Env::from_process();
    // `--project NAME` is off in a sandboxed session (`sandbox_refusal`, once the line is parsed)
    if let Which::Named(name) = &options.which
        && let Err(done) = cli::sandbox_gate(&env, "memories", &[("project", name)])
    {
        return done;
    }
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = MemoriesCall {
        env: &env,
        sandboxed: sandbox::active(&env),
        cwd: &cwd,
        store,
        today: &today,
        columns: Some(columns(&env, terminal::columns)),
        options: &options,
    };
    cli::answer(memories(&call))
}

#[cfg(test)]
mod tests;
