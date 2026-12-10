//! Mirrors `memory_cli/commands/read.py` (`cmd_topics`).
//!
//! `mem topics`, native. As `find.rs`: the binary prints only what the Python engine prints, and any other call (a
//! parse error, a store that does not exist, a sandboxed or protocol-pinned session, a non-text environment, a
//! topics file or a note whose YAML error Python words) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] topics [ID]`. `--help` comes from clap.

use crate::cli::{self, Parsed, Step};
use clap::{Arg, Command};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop, TopicRow};
use std::ffi::OsString;

fn command() -> Command {
    Command::new("topics")
        .bin_name("mem topics")
        .about("print the topic tree with note counts")
        .disable_version_flag(true)
        .arg(
            Arg::new("topic")
                .value_name("ID")
                .help("print only this topic's subtree"),
        )
}

/// What `mem topics WORDS...` asks: the subtree to print (`None`: all), `None` when Python must answer it first.
fn plan(rest: &[OsString], env: &Env) -> Option<Step<Option<String>>> {
    if cli::defers_for_sandbox_clock_or_protocol(env) || !cli::environment_is_text() {
        return None;
    }
    match cli::parse(command(), &cli::plain_words(rest)?) {
        Parsed::Help(error) => Some(Step::Help(error)),
        Parsed::Matches(matches) => Some(Step::Run(matches.get_one::<String>("topic").cloned())),
        Parsed::Defer => None,
    }
}

/// `{'  ' * depth}{id}\t{notes}` per row.
fn render(rows: &[TopicRow]) -> String {
    rows.iter().fold(String::new(), |mut out, row| {
        out.push_str(&"  ".repeat(row.depth));
        out.push_str(&row.id);
        out.push('\t');
        out.push_str(&row.notes.to_string());
        out.push('\n');
        out
    })
}

/// Runs `mem topics` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["topics"])?;
    let env = Env::from_process();
    let topic = match plan(rest, &env)? {
        Step::Help(error) => return Some(cli::print_help(&error)),
        Step::Run(topic) => topic,
    };
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() {
        return None;
    }
    match notes::topic_tree(&root, topic.as_deref()) {
        Ok(tree) => {
            let warnings =
                tree.warnings.join("\n") + if tree.warnings.is_empty() { "" } else { "\n" };
            let sent = cli::emit(render(&tree.rows).as_bytes(), warnings.as_bytes());
            Some(sent.err().unwrap_or(0))
        }
        Err(Stop::Message(message)) => {
            eprintln!("mem: cannot find: {message}");
            Some(1)
        }
        Err(Stop::Unsupported) => None,
    }
}

#[cfg(test)]
mod tests;
