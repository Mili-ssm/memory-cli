//! Mirrors `memory_cli/commands/projects.py` (`_projects_list`, `_projects_children`, `_projects_add`,
//! `_projects_remove`).
//!
//! `mem projects list`, `mem projects children`, `mem projects add PATH [--name NAME]` and
//! `mem projects remove NAME`. `main.rs` hands this parser the canonical argv (`cli::canonical`), so `--name=NAME`
//! and an abbreviated `--na` arrive spelled in full; a value that starts with a dash, `--help`, an unknown option and
//! every case `mem_core::memories::project_registry` leaves to Python go to `mem-py` unchanged: the decision is made
//! before the first write. `link` and `unlink` are other modules'.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{
    ProjectsChildrenCall, ProjectsListCall, projects_add, projects_children, projects_list,
    projects_remove,
};
use mem_core::platform::sandbox;
use std::ffi::OsString;

/// What the call asks.
#[derive(Debug, PartialEq, Eq)]
enum Words<'a> {
    List,
    Children,
    Add {
        path: &'a str,
        name: Option<&'a str>,
    },
    Remove(&'a str),
}

/// A word argparse takes as a value: text that does not start with a dash.
fn value(word: &OsString) -> Option<&str> {
    word.to_str()
        .filter(|w| !w.is_empty() && !w.starts_with('-'))
}

/// `None` for any shape Python's parser may read differently.
fn parse<'a>(verb: &str, rest: &'a [OsString]) -> Option<Words<'a>> {
    match (verb, rest) {
        ("list", []) => Some(Words::List),
        ("children", []) => Some(Words::Children),
        ("remove", [name]) => Some(Words::Remove(value(name)?)),
        // `Path("")` is the working folder
        ("add", [path]) if path.is_empty() => Some(Words::Add {
            path: ".",
            name: None,
        }),
        ("add", [path]) => Some(Words::Add {
            path: value(path)?,
            name: None,
        }),
        ("add", [path, option, name]) if option == "--name" => Some(Words::Add {
            path: value(path)?,
            name: Some(value(name)?),
        }),
        ("add", [option, name, path]) if option == "--name" => Some(Words::Add {
            path: value(path)?,
            name: Some(value(name)?),
        }),
        _ => None,
    }
}

/// Runs `mem projects list|add|remove` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root, rest) = cli::split_args(args, &["projects"]).or_not_mine()?;
    let (verb, options) = rest
        .split_first()
        .or_byte_exact("a projects call with no subcommand")?;
    let Some(verb) = verb
        .to_str()
        .filter(|v| ["list", "children", "add", "remove"].contains(v))
    else {
        return cli::not_mine();
    };
    // Python writes a registry entry with no name, which then makes the registry unreadable
    if verb == "add"
        && options
            .windows(2)
            .any(|pair| pair[0] == "--name" && pair[1].is_empty())
    {
        return Ok(cli::refuse("--name must not be empty."));
    }
    let words = parse(verb, options).or_unparsed(&["projects"], rest)?;
    let env = Env::from_process();
    let today = config::today(&env);
    let outcome = match words {
        Words::Add { path, name } => projects_add(&env, path, name, &today),
        Words::Remove(name) => projects_remove(&env, name),
        Words::Children => {
            let store = cli::resolve_store(root, &env)?;
            let cwd = cli::current_dir()?;
            projects_children(&ProjectsChildrenCall {
                env: &env,
                sandboxed: sandbox::active(&env),
                cwd: &cwd,
                store: store.as_deref().filter(|folder| folder.is_dir()),
                today: &today,
            })
        }
        Words::List => {
            let store = cli::resolve_store(root, &env)?;
            projects_list(&ProjectsListCall {
                env: &env,
                sandboxed: sandbox::active(&env),
                store: store.as_deref().filter(|folder| folder.is_dir()),
                today: &today,
            })
        }
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Words, parse};
    use crate::cli::argv;

    #[test]
    fn each_verb_in_its_plain_shapes_is_native() {
        assert_eq!(parse("list", &[]), Some(Words::List));
        assert_eq!(parse("children", &[]), Some(Words::Children));
        assert_eq!(parse("remove", &argv(&["app"])), Some(Words::Remove("app")));
        let named = Some(Words::Add {
            path: "p",
            name: Some("n"),
        });
        assert_eq!(parse("add", &argv(&["p", "--name", "n"])), named);
        assert_eq!(parse("add", &argv(&["--name", "n", "p"])), named);
        assert_eq!(
            parse("add", &argv(&["p"])),
            Some(Words::Add {
                path: "p",
                name: None
            })
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for (verb, other) in [
            ("list", &["x"][..]),
            ("children", &["x"]),
            ("remove", &[]),
            ("remove", &["-x"]),
            ("remove", &["a", "b"]),
            ("add", &[]),
            ("add", &["-p"]),
            ("add", &["p", "--name"]),
            ("add", &["p", "--name", "-n"]),
            ("add", &["p", "--name", ""]),
            ("add", &["p", "--name=n"]),
            ("add", &["p", "--nam", "n"]),
            ("add", &["p", "q"]),
            ("add", &["--help"]),
        ] {
            assert!(parse(verb, &argv(other)).is_none(), "{verb} {other:?}");
        }
    }
}
