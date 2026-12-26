//! Mirrors `memory_cli/commands/sources.py` (`cmd_import`, `cmd_import_recover`).
//!
//! `mem [--root ROOT] import SOURCE [--dry-run] [--overwrite] [--with-sources] [--research-data]`: one source word
//! that does not start with a dash and each flag at most once, spelled in full, in any order around it.
//! `mem [--root ROOT] import-recover`: no word. `--help` and `-h`, a missing source, an abbreviation, a `=` form
//! and every refusal of Python's that this port does not word go to `mem-py` unchanged
//! (`mem_core::notes::import_notes`, `recover_import`): the decision is made before the first write.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::notes::{ImportRequest, import_notes, recover_import};
use std::ffi::OsString;
use std::path::Path;

/// The words and flags of a call of `import`.
#[derive(Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four flags of `mem import`, as argparse reads them"
)]
struct Words<'a> {
    source: &'a str,
    dry_run: bool,
    overwrite: bool,
    with_sources: bool,
    research_data: bool,
}

/// The call as `import` reads it; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let mut source = None;
    let mut flags = [false; 4];
    for word in rest {
        let text = word.to_str()?;
        let slot = match text {
            "--dry-run" => Some(0),
            "--overwrite" => Some(1),
            "--with-sources" => Some(2),
            "--research-data" => Some(3),
            _ => None,
        };
        if let Some(i) = slot {
            (!std::mem::replace(&mut flags[i], true)).then_some(())?;
        } else {
            (!text.starts_with('-') && source.is_none()).then_some(())?;
            source = Some(text);
        }
    }
    let [dry_run, overwrite, with_sources, research_data] = flags;
    Some(Words {
        source: source?,
        dry_run,
        overwrite,
        with_sources,
        research_data,
    })
}

fn import(root_arg: Option<&str>, rest: &[OsString]) -> Handled {
    let words = parse(rest).or_unparsed(&["import"], rest)?;
    let env = Env::from_process();
    if let Err(done) = cli::sandbox_gate(&env, "import", &[]) {
        return done;
    }
    let store = match cli::writable_store_folder(root_arg, &env, "import") {
        Ok(root) => mem_core::files::resolve(&root),
        Err(done) => return done,
    };
    let cwd = std::env::current_dir().ok();
    let scratch_parent = std::env::temp_dir();
    let request = ImportRequest {
        env: &env,
        store: &store,
        source: words.source,
        dry_run: words.dry_run,
        overwrite: words.overwrite,
        with_sources: words.with_sources,
        research_data: words.research_data,
        cwd: cwd.as_deref(),
        scratch_parent: &scratch_parent,
        new_group: &cli::new_group,
    };
    cli::answer(import_notes(&request))
}

fn recover(root_arg: Option<&str>) -> Handled {
    let env = Env::from_process();
    let store = cli::store_folder_refusing(root_arg, &env)
        .and_then(|store| cli::listed_note_folders(&store).map(|()| store));
    match store {
        Ok(store) => cli::answer(recover_import(Path::new(&store))),
        Err(done) => done,
    }
}

/// Runs `mem import` or `mem import-recover` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    if let Some((root_arg, rest)) = cli::split_args(args, &["import"]) {
        return import(root_arg, rest);
    }
    let (root_arg, rest) = cli::split_args(args, &["import-recover"]).or_not_mine()?;
    if !rest.is_empty() {
        return Err(cli::unparsed(&["import-recover"], rest));
    }
    recover(root_arg)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn the_source_and_the_flags_are_read_in_any_order() {
        let call = argv(&["--dry-run", "src", "--overwrite"]);
        let words = parse(&call).expect("native");
        assert_eq!(words.source, "src");
        assert!(words.dry_run && words.overwrite && !words.with_sources && !words.research_data);
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for call in [
            &[][..],
            &["--dry-run"],
            &["a", "b"],
            &["a", "--dry-run", "--dry-run"],
            &["a", "--dry"],
            &["a", "--overwrite=1"],
            &["-h"],
            &["a", "-h"],
            &["--", "a"],
            &["-x"],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_none(), "{call:?}");
        }
    }
}
