//! Mirrors `memory_cli/commands/projects.py` (`_projects_link`).
//!
//! `mem projects link [--name NAME] [--alias ALIAS]... [--add-remote URL]...`, native with each option spelled in
//! full, its value in the next word and not starting with a dash. `--root`, `=` forms, abbreviations, `--help`, an
//! unknown option or a word that is no option, and every case `mem_core::memories::link_project` leaves to Python
//! go to `mem-py` unchanged: the decision is made before the first write.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{Outcome, ProjectLinkRequest, link_project};
use std::ffi::OsString;

/// The options of the call: `--name` once, `--alias` and `--add-remote` any number of times.
#[derive(Debug, Default, PartialEq, Eq)]
struct Words<'a> {
    name: Option<&'a str>,
    aliases: Vec<&'a str>,
    add_remotes: Vec<&'a str>,
}

/// `None` for a missing or dash-led value, a repeated `--name` and every other word.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let mut words = Words::default();
    let mut rest = rest.iter();
    while let Some(option) = rest.next() {
        let value = rest.next()?.to_str().filter(|v| !v.starts_with('-'))?;
        match option.to_str()? {
            "--name" if words.name.is_none() => words.name = Some(value),
            "--alias" => words.aliases.push(value),
            "--add-remote" => words.add_remotes.push(value),
            _ => return None,
        }
    }
    Some(words)
}

/// Runs `mem projects link` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (None, rest) = cli::split_args(args, &["projects"])? else {
        return None;
    };
    let (link, options) = rest.split_first()?;
    if link != "link" {
        return None;
    }
    let words = parse(options)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let cwd = std::env::current_dir().ok();
    let outcome = link_project(&ProjectLinkRequest {
        env: &env,
        cwd: cwd.as_deref(),
        name: words.name,
        aliases: &words.aliases,
        add_remotes: &words.add_remotes,
        today: &config::today(&env),
    });
    match outcome {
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
mod tests {
    use super::{Words, parse};
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn every_option_in_full_with_its_value_is_native() {
        let call = words(&[
            "--alias",
            "a",
            "--name",
            "n",
            "--add-remote",
            "u",
            "--alias",
            "b",
        ]);
        assert_eq!(
            parse(&call),
            Some(Words {
                name: Some("n"),
                aliases: vec!["a", "b"],
                add_remotes: vec!["u"],
            })
        );
        assert_eq!(parse(&[]), Some(Words::default()));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            &["--name"][..],
            &["--name", "a", "--name", "b"],
            &["--name", "-a"],
            &["--name=a"],
            &["--nam", "a"],
            &["--help"],
            &["extra"],
            &["--alias", "a", "b"],
        ] {
            assert!(parse(&words(other)).is_none(), "{other:?}");
        }
    }
}
