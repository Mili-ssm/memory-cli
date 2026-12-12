//! `mem terms list` and `mem terms add TERM [--soft]` (`commands/admin.py::cmd_terms`, `_terms_list`,
//! `_terms_add`): print the forbidden-terms list, or add one term to it.
//!
//! `add` writes in Python's order: the list with its header when there is none (`ensure_terms_file`), then the
//! line, appended. Everything the port cannot say like Python goes to Python before any write: a list it cannot
//! look up, a list or folder it cannot make. `remove` and `--kind` are not here.

use super::command::screen::make_terms_list;
use super::command::{Outcome, defer_unported, done};
use super::scan::{ListError, Term, parse_term, read_terms};
use crate::config::{self, Env};
use crate::files::os_message;
use crate::py::squash;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

const FORBIDDEN_TERMS: &str = "forbidden-terms";

/// What the call asks of the list.
pub enum Request<'a> {
    List,
    Add { term: &'a str, soft: bool },
}

/// `_term_class`.
fn class(term: &Term) -> String {
    match (term.soft, &term.kind) {
        (false, _) => "hard".to_owned(),
        (true, Some(kind)) => format!("soft[{kind}]"),
        (true, None) => "soft".to_owned(),
    }
}

fn refuse(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// What `_terms_add` decides from the list it read.
#[derive(Debug, PartialEq, Eq)]
enum Add {
    Refused,
    Listed,
    /// The line to append and the term it makes.
    Append(String, Term),
}

/// `_terms_add` up to its first write.
fn plan_add(terms: &[Term], term: &str, soft: bool) -> Add {
    let text = squash(term);
    if text.is_empty() || text.starts_with('#') || parse_term(&text, 0).is_some_and(|t| t.soft) {
        return Add::Refused;
    }
    let line = if soft { format!("soft: {text}") } else { text };
    let Some(new) = parse_term(&line, 0) else {
        return Add::Refused;
    };
    if terms
        .iter()
        .any(|t| (&t.text, t.soft, &t.kind) == (&new.text, new.soft, &new.kind))
    {
        return Add::Listed;
    }
    Add::Append(line, new)
}

/// `path.open("a")` of the line, after a line break when the file lacks the last one.
fn append(path: &Path, line: &str) -> std::io::Result<()> {
    let existing = std::fs::read(path)?;
    // `read_text` reads with universal newlines: a final CR counts as a line break
    let ended = existing.last().is_none_or(|b| matches!(b, b'\n' | b'\r'));
    let separator = if ended { "" } else { "\n" };
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(format!("{separator}{line}\n").as_bytes())
}

/// Runs the subcommand. Nothing is written when the answer is [`Outcome::Defer`].
#[must_use]
pub fn terms_command(env: &Env, request: &Request<'_>) -> Outcome {
    let Some(path) = config::config_dir(env).map(|base| base.join(FORBIDDEN_TERMS)) else {
        return refuse("neither XDG_CONFIG_HOME nor HOME is set: the term list has no place.");
    };
    let listed = match read_terms(&path) {
        Ok(terms) => terms,
        Err(ListError::Unreadable) => {
            return refuse(&format!(
                "the forbidden-terms list cannot be used ({}).",
                path.display()
            ));
        }
        Err(ListError::Uncertain(why)) => return Outcome::unported(why.0),
    };
    match request {
        Request::List => {
            let mut out = String::new();
            for term in &listed {
                let _ = writeln!(out, "{}\t{}", class(term), term.text);
            }
            done(out, String::new(), 0)
        }
        Request::Add { term, soft } => match plan_add(&listed, term, *soft) {
            Add::Refused => refuse("a term cannot be empty, start with # or start with soft:"),
            Add::Listed => done("already listed\n".to_owned(), String::new(), 0),
            Add::Append(line, new) => {
                if !path.exists()
                    && let Err(Outcome::Defer(why)) = make_list(&path)
                {
                    return Outcome::Defer(why);
                }
                match append(&path, &line) {
                    Ok(()) => done(format!("{}\t{}\n", class(&new), new.text), String::new(), 0),
                    Err(error) => refuse(&format!(
                        "the forbidden-terms list cannot be used ({}).",
                        os_message(&error)
                    )),
                }
            }
        },
    }
}

fn make_list(path: &Path) -> Result<(), Outcome> {
    make_terms_list(path).or_else(|_| defer_unported("a forbidden-terms list that cannot be made"))
}

#[cfg(test)]
mod tests {
    use super::{Add, parse_term, plan_add};

    fn listed(lines: &[&str]) -> Vec<super::Term> {
        lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| parse_term(line, i + 1))
            .collect()
    }

    #[test]
    fn a_term_is_squashed_and_refused_when_empty_commented_or_soft() {
        for bad in ["", "   ", "# x", "soft: x", "soft[note]: x"] {
            assert_eq!(plan_add(&[], bad, false), Add::Refused, "{bad:?}");
        }
        let Add::Append(line, new) = plan_add(&[], "  two \t words ", true) else {
            panic!("appended")
        };
        assert_eq!(
            (line.as_str(), new.text.as_str(), new.soft),
            ("soft: two words", "two words", true)
        );
    }

    #[test]
    fn a_term_in_the_list_with_the_same_class_is_listed() {
        let terms = listed(&["acme", "soft: beta", "soft[note]: gamma"]);
        assert_eq!(plan_add(&terms, "acme", false), Add::Listed);
        assert_eq!(plan_add(&terms, "beta", true), Add::Listed);
        assert!(matches!(plan_add(&terms, "beta", false), Add::Append(..)));
        assert!(matches!(plan_add(&terms, "gamma", true), Add::Append(..)));
    }
}
