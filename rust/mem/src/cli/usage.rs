//! The usage errors and `--help` of the argparse parsers, answered with this binary's own text.
//!
//! When no native command reads a line and [`super::unparsed`] is certain that argparse refuses it (an unknown option,
//! a missing value, an invalid choice, a missing required word) or that it asks for help, the binary says so itself,
//! with Python's exit status: 2 and a `usage:` line plus `mem <command>: error: <message>` on stderr, or 0 and the
//! help on stdout. Nothing is written. The words (names, metavars, help texts) come from the table generated from
//! Python's parsers (`usage_table.rs`); the layout is this module's, so it does not depend on the Python version.

use super::canonical::rooted;
use super::options::NODES;
use super::unparsed::{Said, find, said};
use super::usage_table::{COMMANDS, ROOT, Shown, WORDS, Words};
use mem_core::platform::text_mode;
use std::ffi::OsString;
use std::fmt::Write as _;

/// Prints what argparse says to `args` (the line as written) and returns its exit status; `None` when argparse
/// accepts the line or its reading is not certain, so Python runs it.
pub(crate) fn answer(args: &[OsString]) -> Option<i32> {
    match said(&rooted(args))? {
        Said::Help { path } => {
            text_mode::write_stdout(&help(words(&path)?, &path));
            Some(0)
        }
        Said::Error { path, message } => error(&path, &message),
    }
}

/// The usage error of a line argparse refuses for certain, said before any command reads it: the command parsers
/// then take the word after an option as its value, whatever it starts with. `None` for a line argparse accepts or
/// may accept, a help request and a command the table lacks.
pub(crate) fn refused(args: &[OsString]) -> Option<i32> {
    let args = rooted(args);
    let command = match args.first()?.to_str()? {
        "--root" => args.get(2)?,
        joined if joined.starts_with("--root=") => args.get(1)?,
        _ => args.first()?,
    };
    find(NODES, command.to_str()?)?;
    match said(&args)? {
        Said::Help { .. } => None,
        Said::Error { path, message } => error(&path, &message),
    }
}

/// A usage error of the parser `path`: its usage line, `<prog>: error: <message>` and the exit status 2; `None` for
/// a parser the table lacks.
pub(crate) fn error(path: &str, message: &str) -> Option<i32> {
    let prog = prog(path);
    text_mode::write_stderr(&format!("{}{prog}: error: {message}\n", usage(path)?));
    Some(2)
}

/// A refusal of the command's own checks (`mem.py` `_dispatch`: `common.UsageError` becomes `parser.error`, which
/// speaks for the root parser): the root usage line, `mem: error: <message>`, and the exit status 2. The layout of
/// the usage line is this binary's, as for every usage error.
pub(crate) fn refusal(message: &str) -> i32 {
    text_mode::write_stderr(&format!(
        "{}mem: error: {message}\n",
        usage("").unwrap_or_default()
    ));
    2
}

fn prog(path: &str) -> String {
    if path.is_empty() {
        "mem".to_owned()
    } else {
        format!("mem {path}")
    }
}

fn words(path: &str) -> Option<&'static Words> {
    if path.is_empty() {
        return Some(&ROOT);
    }
    WORDS.iter().find(|words| words.path == path)
}

/// The names of the subcommands of the parser `path` (the commands, for the root), in the parser's order.
fn subcommands(path: &str) -> Vec<&'static str> {
    if path.is_empty() {
        return COMMANDS.to_vec();
    }
    find(NODES, path).map_or_else(Vec::new, |node| node.subcommands.to_vec())
}

/// `usage: mem related [-h] [--limit LIMIT] PATH`, then a newline.
fn usage(path: &str) -> Option<String> {
    let words = words(path)?;
    let mut line = format!("usage: {}", prog(path));
    for option in words.options {
        let _ = write!(line, " {}", option_usage(option));
    }
    for (token, _) in words.positionals {
        let _ = write!(line, " {token}");
    }
    let names = subcommands(path);
    if !names.is_empty() {
        let _ = write!(line, " {{{}}} ...", names.join(","));
    }
    line.push('\n');
    Some(line)
}

fn option_usage(option: &Shown) -> String {
    let name = option.names.first().copied().unwrap_or_default();
    let text = if option.args.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {}", option.args)
    };
    if option.required {
        text
    } else {
        format!("[{text}]")
    }
}

/// What `mem <command> --help` prints: the usage line, what the command is for, its positionals and its options.
fn help(words: &Words, path: &str) -> String {
    let mut text = usage(path).unwrap_or_default();
    if !words.about.is_empty() {
        let _ = write!(text, "\n{}\n", words.about);
    }
    let names = subcommands(path);
    if !names.is_empty() || !words.positionals.is_empty() {
        text.push_str("\npositional arguments:\n");
        if !names.is_empty() {
            let _ = writeln!(text, "  {{{}}}", names.join(","));
        }
        for (token, about) in words.positionals {
            let _ = writeln!(text, "{}", entry(token, about));
        }
    }
    text.push_str("\noptions:\n");
    for option in words.options {
        let spellings = option.names.join(", ");
        let label = if option.args.is_empty() {
            spellings
        } else {
            format!("{spellings} {}", option.args)
        };
        let _ = writeln!(text, "{}", entry(&label, option.help));
    }
    text
}

/// One help line: the label, and the help text on the same line when the label is short, else on the next.
fn entry(label: &str, about: &str) -> String {
    match (about.is_empty(), label.len() <= 20) {
        (true, _) => format!("  {label}"),
        (false, true) => format!("  {label:<22}{about}"),
        (false, false) => format!("  {label}\n{:24}{about}", ""),
    }
}

#[cfg(test)]
mod tests;
