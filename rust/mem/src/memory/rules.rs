//! Mirrors `memory_cli/commands/memory/listing.py` (`cmd_rules`).
//!
//! `mem rules`, native for `[--more [TOPIC]] [--layout flat|grouped|digest]`, each at most once and spelled in full.
//! `--read`, `--unread` (they write state or take the lock), an `=` form, an abbreviation, `--help` and a parse
//! error go to `mem-py` unchanged, and so does a store with lessons that wait for a short form.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{More, Outcome, RulesCall, rules_listing};
use std::ffi::OsString;

const LAYOUTS: [&str; 3] = ["flat", "grouped", "digest"];

/// `--more` and `--layout` as the words ask for them; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<(More<'_>, Option<&str>)> {
    let (mut more, mut layout) = (More::No, None);
    let mut words = rest.iter().map(|word| word.to_str()).peekable();
    while let Some(word) = words.next() {
        match word? {
            "--more" if more == More::No => {
                more = match words.next_if(|next| next.is_some_and(|t| !t.starts_with('-'))) {
                    Some(topic) => More::Topic(topic.filter(|t| !t.is_empty())?),
                    None => More::All,
                };
            }
            "--layout" if layout.is_none() => {
                layout = Some(words.next()??).filter(|l| LAYOUTS.contains(l));
                layout?;
            }
            _ => return None,
        }
    }
    Some((more, layout))
}

/// Runs `mem rules` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["rules"])?;
    let (more, layout) = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = RulesCall {
        env: &env,
        cwd: &cwd,
        store,
        today: &today,
        more,
        layout,
    };
    match rules_listing(&call) {
        Outcome::Defer(_) => None,
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Some(
            cli::emit(stdout.as_bytes(), stderr.as_bytes())
                .err()
                .unwrap_or(code),
        ),
    }
}

#[cfg(test)]
mod tests;
