//! Why a command line its own parser does not read is handed to Python: argparse refuses it (only its wording is
//! left to Python, `ByteExact`) or accepts it in a form this port does not read (a gap, `Unported`).
//!
//! The options of every command come from [`super::options`], generated from Python's argparse parser. The
//! walk below follows argparse's own reading of the words (`_parse_optional`, `consume_optional`) as far as it is
//! certain: at the first word whose reading depends on something it does not model (a negative number, a word with a
//! space, an option that takes several values, a repeated or short-option cluster) it stops and tells nothing, so a
//! functional gap never hides as byte-only.

use super::UNPARSED;
use super::options::{NODES, Node, Opt, Takes};
use mem_core::memories::{Deferral, Kind};
use std::ffi::OsStr;

const ABBREVIATED: &str = "an abbreviated option";
const EQUALS: &str = "an --opt=value form";
const SEPARATOR: &str = "a -- separator";
const REFUSED: &str = "an option argparse refuses";
const AMBIGUOUS: &str = "an ambiguous abbreviated option";
const NO_VALUE: &str = "a missing option value";
const BAD_CHOICE: &str = "an invalid choice";
const NO_REQUIRED: &str = "a missing required option";
const HELP: &str = "a help request";

/// The hand-over for `rest`, the words after the command `path` (`["synthesis", "split"]`; the walk goes on into a
/// subcommand that `rest` names), which the command's own parser did not read.
pub(crate) fn unparsed<S: AsRef<OsStr>>(path: &[&str], rest: &[S]) -> Deferral {
    let words: Option<Vec<&str>> = rest.iter().map(|word| word.as_ref().to_str()).collect();
    words
        .and_then(|words| classify(NODES, path, &words))
        .map_or_else(
            || Deferral::new(Kind::Unported, UNPARSED),
            |(kind, why)| Deferral::new(kind, why),
        )
}

/// What argparse does with `words`, or `None` when that is not certain.
fn classify(nodes: &[Node], path: &[&str], words: &[&str]) -> Option<(Kind, &'static str)> {
    let mut node = find(nodes, &path.join(" "))?;
    let mut seen: Vec<&Opt> = Vec::new();
    let mut accepted: Option<&'static str> = None;
    let mut rest = words.iter().copied();
    while let Some(word) = rest.next() {
        let verdict = if word == "--" {
            return Some((Kind::Unported, accepted.unwrap_or(SEPARATOR)));
        } else if !word.starts_with('-') || word == "-" {
            if node.subcommands.is_empty() {
                continue;
            }
            if !node.subcommands.contains(&word) {
                return Some((Kind::ByteExact, BAD_CHOICE));
            }
            node = find(nodes, &format!("{} {word}", node.path))?;
            seen.clear();
            continue;
        } else if is_unreadable(word) {
            return accepted.map(|why| (Kind::Unported, why));
        } else {
            read_option(node, word, &mut rest)?
        };
        match verdict {
            Read::Refused(why) => return Some((Kind::ByteExact, why)),
            Read::Taken(opt, form) => {
                accepted = accepted.or(form);
                seen.push(opt);
            }
        }
    }
    if node.subcommands.is_empty()
        && node
            .options
            .iter()
            .any(|opt| opt.required && !seen.iter().any(|taken| std::ptr::eq(*taken, opt)))
    {
        return Some((Kind::ByteExact, NO_REQUIRED));
    }
    accepted.map(|why| (Kind::Unported, why))
}

fn is_known(node: &Node, name: &str) -> bool {
    node.options.iter().any(|opt| opt.names.contains(&name))
}

fn find<'a>(nodes: &'a [Node], path: &str) -> Option<&'a Node> {
    nodes.iter().find(|node| node.path == path)
}

/// A dash-led word whose reading argparse leaves to the version or the surrounding text: a number (`-5`,
/// `-1e3`), or a word with a space.
fn is_unreadable(word: &str) -> bool {
    word.contains(char::is_whitespace)
        || word
            .chars()
            .nth(1)
            .is_some_and(|second| second.is_ascii_digit() || second == '.')
}

fn is_option_like(word: &str) -> bool {
    word.starts_with('-') && word != "-"
}

enum Read<'a> {
    /// argparse errors out here.
    Refused(&'static str),
    /// The option the word names, and what argparse accepts it as besides the exact spelling.
    Taken(&'a Opt, Option<&'static str>),
}

/// Reads the option `word` (and the value after it, from `rest`); `None` when argparse's reading is not certain.
fn read_option<'n, 'w>(
    node: &'n Node,
    word: &str,
    rest: &mut impl Iterator<Item = &'w str>,
) -> Option<Read<'n>> {
    let (name, explicit) = match word.split_once('=') {
        Some((name, value)) if word.starts_with("--") || is_known(node, name) => {
            (name, Some(value))
        }
        _ => (word, None),
    };
    let (opt, abbreviated) = match resolve(node, name, word) {
        Resolved::One(opt, abbreviated) => (opt, abbreviated),
        Resolved::None => return Some(Read::Refused(REFUSED)),
        Resolved::Many => return Some(Read::Refused(AMBIGUOUS)),
        Resolved::Unclear => return None,
    };
    let abbreviation = abbreviated.then_some(ABBREVIATED);
    let form = abbreviation.or(explicit.map(|_| EQUALS));
    match (opt.takes, explicit) {
        (Takes::Other, _) => None,
        (Takes::Nothing | Takes::Help, Some(_)) => {
            word.starts_with("--").then_some(Read::Refused(REFUSED))
        }
        (Takes::Help, None) => Some(Read::Refused(HELP)),
        (Takes::Nothing, None) => Some(Read::Taken(opt, abbreviation)),
        (Takes::One, Some(value)) => Some(taken_with(opt, value, form)),
        (Takes::One, None) => {
            let Some(value) = rest.next() else {
                return Some(Read::Refused(NO_VALUE));
            };
            if value == "--" || is_unreadable(value) {
                return None;
            }
            if is_option_like(value) {
                return Some(Read::Refused(NO_VALUE));
            }
            Some(taken_with(opt, value, form))
        }
    }
}

fn taken_with<'a>(opt: &'a Opt, value: &str, form: Option<&'static str>) -> Read<'a> {
    if opt.choices.is_empty() || opt.choices.contains(&value) {
        Read::Taken(opt, form)
    } else {
        Read::Refused(BAD_CHOICE)
    }
}

enum Resolved<'a> {
    /// The option, and whether the word was an abbreviation of it.
    One(&'a Opt, bool),
    None,
    Many,
    Unclear,
}

/// argparse's `_parse_optional`: an exact option string (`name`, the part before an `=` that names an option, or
/// the whole `word`), else the options whose long spelling starts with the word.
fn resolve<'a>(node: &'a Node, name: &str, word: &str) -> Resolved<'a> {
    if let Some(opt) = node.options.iter().find(|opt| opt.names.contains(&name)) {
        return Resolved::One(opt, false);
    }
    if !word.starts_with("--") {
        // short options: `-n5`, `-hx` and clusters are read one letter at a time
        let known = node
            .options
            .iter()
            .any(|opt| opt.names.iter().any(|spelling| word.starts_with(spelling)));
        return if known {
            Resolved::Unclear
        } else {
            Resolved::None
        };
    }
    if !node.abbrev {
        return Resolved::None;
    }
    let prefix = name;
    let matches: Vec<&Opt> = node
        .options
        .iter()
        .filter(|opt| {
            opt.names
                .iter()
                .any(|spelling| spelling.starts_with("--") && spelling.starts_with(prefix))
        })
        .collect();
    match matches.as_slice() {
        [] => Resolved::None,
        [opt] if opt.names.iter().filter(|s| s.starts_with(prefix)).count() == 1 => {
            Resolved::One(opt, true)
        }
        [_] => Resolved::Unclear,
        _ => Resolved::Many,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn opt(
        names: &'static [&'static str],
        takes: Takes,
        choices: &'static [&'static str],
        required: bool,
    ) -> Opt {
        Opt {
            names,
            takes,
            choices,
            required,
        }
    }

    static OPTIONS: [Opt; 7] = [
        opt(&["-h", "--help"], Takes::Help, &[], false),
        opt(&["--claim"], Takes::One, &[], true),
        opt(&["--clip"], Takes::Nothing, &[], false),
        opt(&["--level"], Takes::One, &["low", "high"], false),
        opt(&["--hook"], Takes::Nothing, &[], false),
        opt(&["--many"], Takes::Other, &[], false),
        opt(&["-n"], Takes::One, &[], false),
    ];
    static NODE: [Node; 3] = [
        Node {
            path: "demo",
            abbrev: true,
            options: &OPTIONS,
            subcommands: &[],
        },
        Node {
            path: "group",
            abbrev: true,
            options: &[],
            subcommands: &["leaf"],
        },
        Node {
            path: "group leaf",
            abbrev: false,
            options: &OPTIONS,
            subcommands: &[],
        },
    ];

    fn verdict(path: &[&str], words: &[&str]) -> Option<(Kind, &'static str)> {
        classify(&NODE, path, words)
    }

    fn demo(words: &[&str]) -> Option<(Kind, &'static str)> {
        verdict(&["demo"], words)
    }

    #[test]
    fn an_accepted_form_is_a_gap_that_names_it() {
        let unported = |why| Some((Kind::Unported, why));
        assert_eq!(demo(&["--cla", "x"]), unported(ABBREVIATED));
        assert_eq!(demo(&["--claim=x"]), unported(EQUALS));
        assert_eq!(demo(&["--claim", "x", "--", "y"]), unported(SEPARATOR));
        assert_eq!(demo(&["--cla=x", "--"]), unported(ABBREVIATED));
    }

    #[test]
    fn a_call_argparse_refuses_is_byte_only() {
        let refused = |why| Some((Kind::ByteExact, why));
        assert_eq!(demo(&["--claim", "x", "--bogus"]), refused(REFUSED));
        assert_eq!(demo(&["--cl", "x"]), refused(AMBIGUOUS));
        assert_eq!(demo(&["--claim"]), refused(NO_VALUE));
        assert_eq!(demo(&["--claim", "--clip"]), refused(NO_VALUE));
        assert_eq!(
            demo(&["--claim", "x", "--level", "mid"]),
            refused(BAD_CHOICE)
        );
        assert_eq!(demo(&["--level=mid", "--claim", "x"]), refused(BAD_CHOICE));
        assert_eq!(demo(&["--level", "low"]), refused(NO_REQUIRED));
        assert_eq!(demo(&["--claim", "x", "--help"]), refused(HELP));
        assert_eq!(demo(&["-h"]), refused(HELP));
        assert_eq!(demo(&["--clip=x"]), refused(REFUSED));
    }

    #[test]
    fn an_error_before_a_separator_wins_over_the_gap() {
        assert_eq!(demo(&["--bogus", "--"]), Some((Kind::ByteExact, REFUSED)));
    }

    #[test]
    fn a_subcommand_is_followed_and_judged_by_its_own_options() {
        let refused = |why| Some((Kind::ByteExact, why));
        assert_eq!(verdict(&["group"], &["nope"]), refused(BAD_CHOICE));
        assert_eq!(
            verdict(&["group"], &["leaf", "--claim", "x", "--cla"]),
            refused(REFUSED)
        );
        assert_eq!(verdict(&["group"], &["leaf", "--claim", "x"]), None);
        assert_eq!(verdict(&["group", "leaf"], &["--bogus"]), refused(REFUSED));
    }

    #[test]
    fn what_argparse_reads_in_a_way_not_modelled_is_not_told() {
        assert_eq!(demo(&["--claim", "x"]), None);
        assert_eq!(demo(&["--claim", "-5"]), None);
        assert_eq!(demo(&["--claim", "a b", "-5"]), None);
        assert_eq!(demo(&["--many", "x"]), None);
        assert_eq!(demo(&["-n5"]), None);
        assert_eq!(demo(&["-hx"]), None);
        assert_eq!(demo(&["--claim", "--"]), None);
        assert_eq!(verdict(&["missing"], &["--x"]), None);
        assert_eq!(
            demo(&["--claim", "x", "--hoo"]),
            Some((Kind::Unported, ABBREVIATED))
        );
    }

    #[test]
    fn an_unclear_call_keeps_the_unported_fallback() {
        let held = unparsed(&["find"], &["--limit", "-5"]);
        assert_eq!(held.kind, Kind::Unported);
        assert_eq!(held.why, UNPARSED);
    }

    #[test]
    fn a_word_that_is_not_text_keeps_the_fallback() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let word = OsStr::from_bytes(b"--bogus\xff");
            let held = unparsed(&["find"], &[word]);
            assert_eq!(held.why, UNPARSED);
        }
    }

    #[test]
    fn the_generated_table_judges_real_commands() {
        let real = |path: &[&str], words: &[&str]| classify(NODES, path, words);
        assert_eq!(
            real(&["find"], &["--topic"]),
            Some((Kind::ByteExact, NO_VALUE))
        );
        assert_eq!(
            real(&["find"], &["--limi", "3"]),
            Some((Kind::Unported, ABBREVIATED))
        );
        assert_eq!(
            real(&["new"], &["knowledge", "--slug", "a"]),
            Some((Kind::ByteExact, NO_REQUIRED))
        );
        assert_eq!(
            real(&["show"], &["--nope"]),
            Some((Kind::ByteExact, REFUSED))
        );
    }
}
