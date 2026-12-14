//! `mem terms list`, `mem terms add TERM [--soft [--kind KIND]]` and `mem terms remove TERM`
//! (`commands/admin.py::cmd_terms`, `_terms_list`, `_terms_add`, `_terms_remove`): print the forbidden-terms list,
//! add one term to it, or take a term off.
//!
//! `add` writes in Python's order: the list with its header when there is none (`ensure_terms_file`), then the
//! line, appended. Everything the port cannot say like Python goes to Python before any write: a list it cannot
//! look up, a list or folder it cannot make.

use super::command::screen::make_terms_list;
use super::command::{Outcome, defer_unported, done};
use super::scan::{ListError, Term, parse_term, read_terms};
use crate::config::{self, Env};
use crate::files::os_message;
use crate::py::{self, squash};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

const FORBIDDEN_TERMS: &str = "forbidden-terms";

/// What a term added to the list is: hard, or soft for every kind of memory or for one (`--kind` needs `--soft`,
/// which argparse words as a usage error the caller hands over).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class<'a> {
    Hard,
    Soft { kind: Option<&'a str> },
}

/// What the call asks of the list.
pub enum Request<'a> {
    List,
    Add { term: &'a str, class: Class<'a> },
    Remove { term: &'a str },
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
fn plan_add(terms: &[Term], term: &str, class: Class<'_>) -> Add {
    let text = squash(term);
    if text.is_empty() || text.starts_with('#') || parse_term(&text, 0).is_some_and(|t| t.soft) {
        return Add::Refused;
    }
    let line = match class {
        Class::Hard => text,
        Class::Soft { kind: Some(kind) } => format!("soft[{kind}]: {text}"),
        Class::Soft { kind: None } => format!("soft: {text}"),
    };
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
        Request::Remove { term } => remove(&path, term),
        Request::Add { term, class: asked } => match plan_add(&listed, term, *asked) {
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

/// `_terms_remove`: every line whose term is exactly `term` goes; the list is written back whole, a line break
/// after each line and no byte order mark.
fn remove(path: &Path, term: &str) -> Outcome {
    let text = squash(term);
    // `read_terms` read the list a moment ago; a list that changed since is Python's to read
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Outcome::unported("a forbidden-terms list that cannot be read twice"),
    };
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let Ok(content) = std::str::from_utf8(bytes) else {
        return Outcome::unported("a forbidden-terms list that cannot be read twice");
    };
    let lines = py::splitlines(content);
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| parse_term(line, 0).is_none_or(|found| found.text != text))
        .collect();
    if kept.len() == lines.len() {
        return refuse(&format!("no term {} in the list.", py::repr::repr(&text)));
    }
    let written = kept.iter().fold(String::new(), |mut all, line| {
        all.push_str(line);
        all.push('\n');
        all
    });
    // opening for writing empties the list: a list that cannot be opened is Python's before anything changes
    let Ok(mut file) = std::fs::File::create(path) else {
        return Outcome::unported("a forbidden-terms list that cannot be written");
    };
    if let Err(error) = file.write_all(written.as_bytes()) {
        return refuse(&format!(
            "the forbidden-terms list cannot be used ({}).",
            os_message(&error)
        ));
    }
    done(
        format!("removed {}\n", lines.len() - kept.len()),
        String::new(),
        0,
    )
}

fn make_list(path: &Path) -> Result<(), Outcome> {
    make_terms_list(path).or_else(|_| defer_unported("a forbidden-terms list that cannot be made"))
}

#[cfg(test)]
mod tests {
    use super::{Add, Class, parse_term, plan_add};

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
            assert_eq!(plan_add(&[], bad, Class::Hard), Add::Refused, "{bad:?}");
        }
        let Add::Append(line, new) = plan_add(&[], "  two \t words ", Class::Soft { kind: None })
        else {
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
        let soft = Class::Soft { kind: None };
        let note = Class::Soft { kind: Some("note") };
        assert_eq!(plan_add(&terms, "acme", Class::Hard), Add::Listed);
        assert_eq!(plan_add(&terms, "beta", soft), Add::Listed);
        assert_eq!(plan_add(&terms, "gamma", note), Add::Listed);
        assert!(matches!(
            plan_add(&terms, "beta", Class::Hard),
            Add::Append(..)
        ));
        assert!(matches!(plan_add(&terms, "gamma", soft), Add::Append(..)));
        assert!(matches!(plan_add(&terms, "beta", note), Add::Append(..)));
    }
}
