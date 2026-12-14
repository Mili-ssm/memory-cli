//! Mirrors `memory_cli/commands/admin.py` (`cmd_terms`).
//!
//! `mem terms list`, `mem terms add TERM [--soft [--kind KIND]]` and `mem terms remove TERM`, native with the options
//! spelled in full and the term a word that does not start with a dash. `--root`, `=` forms, abbreviations,
//! `--help` and every other shape go to `mem-py` unchanged, as does what `mem_core::memories::terms_command` cannot
//! say like Python. A call argparse refuses (no subcommand, `--kind` without `--soft`, an unknown kind) is handed over
//! as byte-exact: only argparse's own wording is left to Python.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::memories::Deferral;
use mem_core::memories::{KINDS, TermsClass, TermsRequest, terms_command};
use std::ffi::OsString;

/// The kinds a soft term can be limited to: those of a memory, `note` and `synthesis`.
fn is_kind(word: &str) -> bool {
    KINDS.contains(&word) || matches!(word, "note" | "synthesis")
}

/// The options and the term of `terms add`; `None` for any other shape. A kind without `--soft` comes back as the
/// hand-over argparse's usage error needs.
fn parse_add(options: &[OsString]) -> Result<Option<TermsRequest<'_>>, Deferral> {
    let (mut term, mut soft, mut kind) = (None, false, None);
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let Some(text) = word.to_str() else {
            return Ok(None);
        };
        match text {
            "--soft" if !soft => soft = true,
            "--kind" if kind.is_none() => match words.next().and_then(|value| value.to_str()) {
                Some(value) if is_kind(value) => kind = Some(value),
                _ => return Ok(None),
            },
            _ if text.starts_with('-') => return Ok(None),
            _ if term.replace(text).is_some() => return Ok(None),
            _ => {}
        }
    }
    let class = match (soft, kind) {
        (true, kind) => TermsClass::Soft { kind },
        (false, None) => TermsClass::Hard,
        (false, Some(_)) => return cli::byte_exact("a usage error: --kind needs --soft"),
    };
    Ok(term.map(|term| TermsRequest::Add { term, class }))
}

/// The request of the call; `None` for any other shape.
fn parse(rest: &[OsString]) -> Result<Option<TermsRequest<'_>>, Deferral> {
    let Some((sub, options)) = rest.split_first() else {
        return cli::byte_exact("a terms call with no subcommand");
    };
    Ok(match sub.to_str() {
        Some("list") if options.is_empty() => Some(TermsRequest::List),
        Some("add") => parse_add(options)?,
        Some("remove") => match options {
            [term] => term
                .to_str()
                .filter(|term| !term.starts_with('-'))
                .map(|term| TermsRequest::Remove { term }),
            _ => None,
        },
        _ => None,
    })
}

/// Runs `mem terms` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (None, rest) = cli::split_args(args, &["terms"]).or_not_mine()? else {
        return cli::unported("a --root before terms");
    };
    let request = parse(rest)?.or_unparsed(&["terms"], rest)?;
    let env = Env::from_process();
    cli::answer(terms_command(&env, &request))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;
    use mem_core::memories::{Kind, TermsClass, TermsRequest};

    #[test]
    fn list_add_and_remove_are_native() {
        assert!(matches!(
            parse(&argv(&["list"])),
            Ok(Some(TermsRequest::List))
        ));
        assert!(matches!(
            parse(&argv(&["remove", "acme"])),
            Ok(Some(TermsRequest::Remove { term: "acme" }))
        ));
        assert!(matches!(
            parse(&argv(&["add", "--soft", "x y"])),
            Ok(Some(TermsRequest::Add {
                term: "x y",
                class: TermsClass::Soft { kind: None }
            }))
        ));
        assert!(matches!(
            parse(&argv(&["add", "x"])),
            Ok(Some(TermsRequest::Add {
                term: "x",
                class: TermsClass::Hard
            }))
        ));
        assert!(matches!(
            parse(&argv(&["add", "--soft", "--kind", "note", "x"])),
            Ok(Some(TermsRequest::Add {
                term: "x",
                class: TermsClass::Soft { kind: Some("note") }
            }))
        ));
        assert!(matches!(
            parse(&argv(&["add", "x", "--kind", "pitfall", "--soft"])),
            Ok(Some(TermsRequest::Add {
                term: "x",
                class: TermsClass::Soft {
                    kind: Some("pitfall")
                }
            }))
        ));
    }

    #[test]
    fn what_argparse_refuses_is_handed_over_as_byte_exact() {
        for refused in [
            vec![],
            vec!["add", "x", "--kind", "note"],
            vec!["add", "--kind", "state", "x"],
        ] {
            let held = parse(&argv(&refused)).err().expect("a hand-over");
            assert_eq!(held.kind, Kind::ByteExact, "{refused:?}");
        }
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec!["list", "x"],
            vec!["remove"],
            vec!["remove", "a", "b"],
            vec!["remove", "-x"],
            vec!["remove", "--", "x"],
            vec!["add"],
            vec!["add", "a", "b"],
            vec!["add", "x", "--soft", "--kind", "bogus"],
            vec!["add", "x", "--soft", "--kind"],
            vec!["add", "x", "--soft", "--kind", "note", "--kind", "note"],
            vec!["add", "x", "--soft", "--soft"],
            vec!["add", "x", "--sof"],
            vec!["add", "--", "x"],
            vec!["add", "-x"],
        ] {
            assert!(matches!(parse(&argv(&other)), Ok(None)), "{other:?}");
        }
    }
}
