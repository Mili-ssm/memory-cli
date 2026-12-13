//! Mirrors `memory_cli/commands/projects.py` (`_projects_link`).
//!
//! `mem projects link [--name NAME] [--alias ALIAS]... [--add-remote URL]...`, native with each option spelled in
//! full, its value in the next word and not starting with a dash. `=` forms of the options, abbreviations, `--help`, an
//! unknown option or a word that is no option, and every case `mem_core::memories::link_project` leaves to Python
//! go to `mem-py` unchanged: the decision is made before the first write.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{ProjectLinkRequest, link_project};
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
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root, rest) = cli::split_args(args, &["projects"]).or_not_mine()?;
    if root.is_some_and(str::is_empty) {
        return cli::unported("an empty --root before projects");
    }
    let (link, options) = rest
        .split_first()
        .or_byte_exact("a projects call with no subcommand")?;
    if link != "link" {
        return cli::not_mine();
    }
    let words = parse(options).or_unparsed(&["projects"], rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox(&env) {
        return cli::projects_refusal(&env);
    }
    let cwd = std::env::current_dir().ok();
    let outcome = link_project(&ProjectLinkRequest {
        env: &env,
        root,
        cwd: cwd.as_deref(),
        name: words.name,
        aliases: &words.aliases,
        add_remotes: &words.add_remotes,
        today: &config::today(&env),
    });
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Words, parse};
    use crate::cli::argv;

    #[test]
    fn every_option_in_full_with_its_value_is_native() {
        let call = argv(&[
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
            assert!(parse(&argv(other)).is_none(), "{other:?}");
        }
    }
}
