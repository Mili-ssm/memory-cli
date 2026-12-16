//! Mirrors `memory_cli/commands/sources.py` (`cmd_fetch_sources`).
//!
//! `mem [--root ROOT] fetch-sources [PATH...] [--force] [--text-only]`: the paths first, then each flag spelled in
//! full (argparse reads a path that follows a flag differently by version, so that order and every other shape,
//! `-h`, abbreviations and `=` forms go to `mem-py` unchanged). The answer is native only where no note would be
//! downloaded the way Python does not (`mem_core::notes::fetch_sources`); every other run is handed over before
//! anything is written, and a download that has started is never handed over.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::notes::{FetchNetwork, FetchSourcesRequest, fetch_page, fetch_sources};
use mem_core::platform::sandbox;
use std::ffi::OsString;

/// The words of a call: the paths, then the flags.
#[derive(Debug, PartialEq, Eq)]
struct Words {
    paths: Vec<String>,
    force: bool,
    text_only: bool,
}

fn parse(rest: &[OsString]) -> Option<Words> {
    let mut words = Words {
        paths: Vec::new(),
        force: false,
        text_only: false,
    };
    let mut flagged = false;
    for word in rest {
        match word.to_str()? {
            "--force" => (words.force, flagged) = (true, true),
            "--text-only" => (words.text_only, flagged) = (true, true),
            text if text.starts_with('-') || flagged => return None,
            text => words.paths.push(text.to_owned()),
        }
    }
    Some(words)
}

fn fetch(root_arg: Option<&str>, rest: &[OsString]) -> Handled {
    let words = parse(rest).or_unparsed(&["fetch-sources"], rest)?;
    let env = Env::from_process();
    if let Err(done) = cli::sandbox_gate(&env, "fetch-sources", &[]) {
        return done;
    }
    let store = match cli::writable_store_folder(root_arg, &env, "fetch-sources") {
        Ok(root) => root,
        Err(done) => return done,
    };
    if !cli::environment_is_text() {
        return cli::unported("an environment that is not text");
    }
    let cwd = cli::current_dir()?;
    let sandboxed = sandbox::active(&env);
    let network = FetchNetwork {
        fetch: &|url| fetch_page(url, sandboxed),
        pause: &std::thread::sleep,
    };
    let request = FetchSourcesRequest {
        env: &env,
        store: &store,
        cwd: &cwd,
        paths: &words.paths,
        force: words.force,
        text_only: words.text_only,
        network: &network,
    };
    cli::answer(fetch_sources(&request))
}

/// Runs `mem fetch-sources` and returns its exit code; `None` when the call is not one this binary answers by
/// itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["fetch-sources"]).or_not_mine()?;
    fetch(root_arg, rest)
}

#[cfg(test)]
mod tests {
    use super::{Words, parse};
    use crate::cli::argv;

    #[test]
    fn the_paths_come_before_the_flags() {
        let call = argv(&["a.md", "b.md", "--text-only", "--force", "--force"]);
        assert_eq!(
            parse(&call),
            Some(Words {
                paths: vec!["a.md".into(), "b.md".into()],
                force: true,
                text_only: true
            })
        );
        assert_eq!(
            parse(&argv(&[""])).map(|w| w.paths),
            Some(vec![String::new()])
        );
        assert!(parse(&[]).is_some());
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for call in [
            &["--force", "a"][..],
            &["a", "--force", "b"],
            &["a", "--text"],
            &["--text-only=1"],
            &["-h"],
            &["--help"],
            &["--"],
            &["-x"],
            &["-"],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_none(), "{call:?}");
        }
    }
}
