//! Mirrors `memory_cli/commands/memory/listing.py` (`cmd_rules`).
//!
//! `mem rules`, native for `[--more [TOPIC]] [--layout flat|grouped|digest] [--unread | --read HANDLE... | all]`.
//! The command line arrives in canonical form (`cli::canonical`: abbreviations and `--more=x` already spelled out).
//! `--help`, a parse error and a fill attempts count beyond 64 bits go to `mem-py` unchanged. The line about lessons
//! that wait for a short form is worded here from the fill attempts, as Python does without running the fill.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{More, RulesCall, UnreadCall, rules_listing, rules_unread};
use mem_core::platform::sandbox;
use std::ffi::OsString;

const LAYOUTS: [&str; 3] = ["flat", "grouped", "digest"];

/// The options of one call, as argparse keeps them: the last of a repeated option wins.
#[derive(Debug, PartialEq, Eq)]
struct Options<'a> {
    more: More<'a>,
    layout: Option<&'a str>,
    unread: bool,
    read: Option<Vec<&'a str>>,
}

/// Whether `word` after `--more` or `--read` is a value: argparse reads a word that does not start with a dash so,
/// and a dash-led one only when `cli::is_dash_value` is certain of it (`-5`); any other stays an option here.
fn is_value(word: &str) -> bool {
    !word.starts_with('-') || cli::is_dash_value(&["rules"], word)
}

/// The words `rest` (in canonical form: options in full, `--more=x` as `--more x`) as [`Options`]; `None` for any
/// other shape.
fn parse(rest: &[OsString]) -> Option<Options<'_>> {
    let mut options = Options {
        more: More::No,
        layout: None,
        unread: false,
        read: None,
    };
    let mut words = rest.iter().map(|word| word.to_str()).peekable();
    while let Some(word) = words.next() {
        match word? {
            "--more" => {
                options.more = match words.next_if(|next| next.is_some_and(is_value)) {
                    Some(topic) => More::Topic(topic?),
                    None => More::All,
                };
            }
            "--layout" => {
                let layout = words.next()??;
                options.layout = Some(layout).filter(|l| LAYOUTS.contains(l));
                options.layout?;
            }
            "--unread" => options.unread = true,
            "--read" => {
                let mut handles = Vec::new();
                while let Some(handle) = words.next_if(|next| next.is_some_and(is_value)) {
                    handles.push(handle?);
                }
                if handles.is_empty() {
                    return None;
                }
                options.read = Some(handles);
            }
            _ => return None,
        }
    }
    Some(options)
}

/// Runs `mem rules` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["rules"]).or_not_mine()?;
    let options = parse(rest).or_unparsed(&["rules"], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    if options.unread || options.read.is_some() {
        let call = UnreadCall {
            env: &env,
            sandboxed: sandbox::active(&env),
            cwd: &cwd,
            store,
            today: &today,
            unread: options.unread,
            read: options.read.as_deref(),
        };
        return cli::answer(rules_unread(&call));
    }
    let call = RulesCall {
        env: &env,
        sandboxed: sandbox::active(&env),
        cwd: &cwd,
        store,
        today: &today,
        more: options.more,
        layout: options.layout,
    };
    cli::answer(rules_listing(&call))
}

#[cfg(test)]
mod tests;
