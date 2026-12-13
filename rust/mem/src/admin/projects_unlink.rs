//! Mirrors `memory_cli/commands/projects.py` (`_projects_unlink`, `_drop`).
//!
//! `mem projects unlink [--drop SLUG]`, native with the option spelled in full, once, its value in the next word
//! and not starting with a dash. `=` forms of the options, abbreviations, `--help`, an unknown option or a word that is
//! no option, and every case `mem_core::memories::unlink_project` leaves to Python go to `mem-py` unchanged: the
//! decision is made before the first write.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{ProjectUnlinkRequest, unlink_project};
use std::ffi::OsString;

/// The slug of `--drop`, `None` without the option; `Err` for any other shape.
fn parse(rest: &[OsString]) -> Result<Option<&str>, ()> {
    match rest {
        [] => Ok(None),
        [option, value] if option == "--drop" => value
            .to_str()
            .filter(|v| !v.starts_with('-'))
            .map(Some)
            .ok_or(()),
        _ => Err(()),
    }
}

/// Runs `mem projects unlink` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root, rest) = cli::split_args(args, &["projects"]).or_not_mine()?;
    if root.is_some_and(str::is_empty) {
        return cli::unported("an empty --root before projects");
    }
    let (unlink, options) = rest
        .split_first()
        .or_byte_exact("a projects call with no subcommand")?;
    if unlink != "unlink" {
        return cli::not_mine();
    }
    let drop = parse(options).ok().or_unparsed(&["projects"], rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox(&env) {
        return cli::projects_refusal(&env);
    }
    let cwd = std::env::current_dir().ok();
    let outcome = unlink_project(&ProjectUnlinkRequest {
        env: &env,
        root,
        cwd: cwd.as_deref(),
        drop,
        today: &config::today(&env),
    });
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn no_option_or_one_drop_with_its_slug_is_native() {
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&argv(&["--drop", "acme-app"])), Ok(Some("acme-app")));
        assert_eq!(parse(&argv(&["--drop", ""])), Ok(Some("")));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            &["--drop"][..],
            &["--drop", "-x"],
            &["--drop=a"],
            &["--dro", "a"],
            &["--drop", "a", "--drop", "b"],
            &["--drop", "a", "b"],
            &["extra"],
            &["--help"],
        ] {
            assert!(parse(&argv(other)).is_err(), "{other:?}");
        }
    }
}
