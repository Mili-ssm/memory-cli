//! The command line the native commands read: every spelling argparse accepts that the per-command parsers do not (an
//! unambiguous abbreviation of a long option, `--opt=value`, a repeated option, a `--` before plain words) written in
//! one form (`--option value`, the last occurrence only). `main` hands the native commands this line and Python the
//! original one, and refuses first (`usage::refused`) the lines argparse refuses: a value may start with a dash here,
//! which argparse would read as an option in two words.
//!
//! The walk uses the rules of [`super::unparsed`] (one reading of argparse's `_parse_optional`) over the generated
//! table. From the first word it cannot model, the line stays as written: an unknown short option, several `=` values,
//! a `--` separator that is not the plain shape of [`separator`], a help word (`-h`, `--help` and its abbreviations),
//! an unknown or ambiguous option, a command the table lacks, a word that is not text. `mem-settle`
//! (`rust/mem/src/bin/mem-settle.rs`) does not normalize.

use super::options::{NODES, Node, Opt, Repeat, Takes, Value};
use super::unparsed::{Resolved, as_value, find, is_option_like, resolve, split_equals};
use mem_core::py;
use std::ffi::OsString;

/// `args` (without the program name) with the spellings above rewritten; equal to `args` when nothing applies.
pub(crate) fn canonical(args: &[OsString]) -> Vec<OsString> {
    canonical_in(NODES, args)
}

fn canonical_in(nodes: &[Node], args: &[OsString]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(args.len());
    let mut at = 0;
    at += root(args, &mut out);
    walk(nodes, &args[at..], &mut out);
    out
}

/// `args` with only an abbreviation of the leading `--root` spelled in full.
pub(super) fn rooted(args: &[OsString]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(args.len());
    let at = root(args, &mut out);
    out.extend_from_slice(&args[at..]);
    out
}

/// Copies the words of the top-level `--root` option (`--root` itself is read by `cli::split_args`; the parser's other
/// option is `-h`), spelling an abbreviation in full; returns how many words it read.
fn root(args: &[OsString], out: &mut Vec<OsString>) -> usize {
    let Some(word) = args.first().and_then(|word| word.to_str()) else {
        return 0;
    };
    let (name, explicit) = match word.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (word, None),
    };
    // `--r` .. `--root`: `--help` and `-h` share no prefix with them beyond `--`
    if name.len() < 3 || !"--root".starts_with(name) {
        return 0;
    }
    match (explicit, args.get(1)) {
        (Some(value), _) if !value.starts_with('-') => out.push(format!("--root={value}").into()),
        (None, Some(value)) if value.to_str().is_some_and(|v| !v.starts_with('-')) => {
            out.extend(["--root".into(), value.clone()]);
            return 2;
        }
        _ => return 0,
    }
    1
}

fn walk(nodes: &[Node], args: &[OsString], out: &mut Vec<OsString>) {
    let mut node: Option<&Node> = None;
    // the plain words read so far as positionals (words an option of several values may own make this unknown)
    let mut positionals = Some(0_usize);
    // an option that came after a positional: argparse reads the positionals in chunks around it
    let mut split = false;
    // the options that keep only their last occurrence, with where each one's words start in `out`
    let mut placed: Vec<(&Opt, usize)> = Vec::new();
    let mut words = args.iter().enumerate();
    while let Some((at, arg)) = words.next() {
        let Some(word) = arg.to_str() else {
            return stop(args, at, out);
        };
        let Some(current) = node else {
            // the first word is the command
            match find(nodes, word) {
                Some(command) => node = Some(command),
                None => return stop(args, at, out),
            }
            out.push(arg.clone());
            continue;
        };
        if word == "--" {
            if let Some(count) = positionals
                && let Some(after) = separator(current, (count, split), &args[at + 1..])
            {
                out.extend_from_slice(after);
                return;
            }
            return stop(args, at, out);
        }
        if !is_option_like(word) || as_value(current, word) == Some(true) {
            if current.subcommands.is_empty() {
                positionals = positionals.map(|count| count + 1);
            } else {
                match current
                    .subcommands
                    .contains(&word)
                    .then(|| find(nodes, &format!("{} {word}", current.path)))
                    .flatten()
                {
                    Some(sub) => {
                        node = Some(sub);
                        placed.clear();
                    }
                    None => return stop(args, at, out),
                }
            }
            out.push(arg.clone());
            continue;
        }
        // argparse matches the name of an option word before it looks at spaces or numbers in it
        if !word.starts_with("--") {
            // a short option with its value, glued or in the next word, stays as written and the walk goes on
            let Some(width) = short_with_value(current, word, args.get(at + 1)) else {
                return stop(args, at, out);
            };
            out.extend_from_slice(&args[at..at + width]);
            words.by_ref().take(width - 1).for_each(drop);
            continue;
        }
        let (name, explicit) = split_equals(current, word);
        let Resolved::One(opt, _) = resolve(current, name, word) else {
            return stop(args, at, out);
        };
        let Some(long) = spelling(opt, name) else {
            return stop(args, at, out);
        };
        let pushed: Vec<OsString> = match (opt.takes, explicit) {
            // an optional or a several-valued option reads the words after it as the commands read them
            (Takes::Nothing, None) => vec![long.into()],
            (Takes::Optional | Takes::Several, None) => {
                // the plain words after it may be its values or positionals: `--` is no longer certain
                positionals = None;
                vec![long.into()]
            }
            // every value of an option of one value goes in the next word, whatever it starts with (a `--for=` is
            // `--for ''`): the command parsers take that word, and `usage::refused` has seen the original line
            (Takes::One, Some(value)) => vec![long.into(), number(opt, value).into()],
            // `--more=x` is `--more x`; `--read=x` is not `--read x` (a word after it is not another value); an empty
            // or dash-led value of an optional one stays as written
            (Takes::Optional, Some(value))
                if !value.is_empty() && (!is_option_like(value) || value == "-") =>
            {
                vec![long.into(), value.into()]
            }
            (Takes::One, None) => {
                let value = words.next().map(|(_, value)| value);
                match value.and_then(|value| value.to_str()) {
                    Some(text) if text != "--" && as_value(current, text) == Some(true) => {
                        vec![long.into(), number(opt, text).into()]
                    }
                    _ => return stop(args, at, out),
                }
            }
            // help (left as written), a flag with a value (argparse refuses it), several values
            _ => return stop(args, at, out),
        };
        split |= positionals.is_none_or(|count| count > 0);
        // a repeat keeps the last value (argparse has checked each one), unless the option collects them
        if matches!(opt.takes, Takes::One | Takes::Nothing) && opt.repeat != Repeat::Append {
            if !forget_earlier(opt, &mut placed, out) {
                return stop(args, at, out);
            }
            placed.push((opt, out.len()));
        }
        out.extend(pushed);
    }
}

/// The words after a `--` that argparse reads the same without it (`after`, which the caller copies without the
/// `--`), or `None` when the line must keep it. `before` is the number of positionals read ahead of the `--`, and
/// whether an option came after the first of them.
///
/// The `--` has no effect when what follows it is plain text for a command that takes exactly those positionals:
/// every word after it is a positional (a word with no leading dash reads so anyway), and the number of them keeps
/// the command inside its bounds (outside them argparse's refusal names the `--`, and Python words it). A second `--`
/// is a word or is dropped, depending on the Python version; a command with subcommands reads the words after it as
/// a command name; a command with positional choices keeps it (the walk would have to check each word against its
/// list); a command with no limit of positionals (argparse's `*` and `+`) reads those on each side of an
/// option as separate chunks, which a `--` changes. Checked against argparse of Python 3.12 and 3.15 by the corpus.
fn separator<'a>(
    node: &Node,
    (before, split): (usize, bool),
    after: &'a [OsString],
) -> Option<&'a [OsString]> {
    let total = before + after.len();
    let plain = after
        .iter()
        .all(|word| word.to_str().is_some_and(|text| !text.starts_with('-')));
    let choices = node.positional_choices.iter().any(|list| !list.is_empty());
    // at the end of a line it says nothing to a parser that has the positionals it needs
    if after.is_empty() {
        let reads = node.max_positionals != Some(0) && before >= node.min_positionals;
        return reads.then_some(after);
    }
    (node.subcommands.is_empty()
        && !choices
        && plain
        && !(split && node.max_positionals.is_none())
        && total >= node.min_positionals
        && node.max_positionals.is_none_or(|most| total <= most))
    .then_some(after)
}

/// The number of words `word`, a short option of one value, takes with that value (glued to it, or `next`).
fn short_with_value(node: &Node, word: &str, next: Option<&OsString>) -> Option<usize> {
    let name = word.get(..2)?;
    node.options
        .iter()
        .find(|opt| opt.takes == Takes::One && opt.names.contains(&name))?;
    if word.len() > 2 {
        return Some(1);
    }
    let value = next?.to_str()?;
    (value != "--" && as_value(node, value) == Some(true)).then_some(2)
}

/// A number `int()` or `float()` reads in another spelling (`" 5 "`, `+5`, `1_000`, other digits, `5e-1`) written the
/// way every parser reads it; any other value, and one the option refuses, stays as written so a refusal names it.
fn number(opt: &Opt, text: &str) -> String {
    let whole = || py::int::int(text).map(|n| n.clamp(i64::MIN.into(), i64::MAX.into()));
    let plain = match opt.value {
        Value::Int => whole().map(|n| n.to_string()),
        Value::IntFrom(least, ..) => whole()
            .filter(|n| *n >= i128::from(least))
            .map(|n| n.to_string()),
        Value::Float => py::float(text).map(|n| n.to_string()),
        _ => None,
    };
    plain.unwrap_or_else(|| text.to_owned())
}

/// argparse keeps the last occurrence: removes the words of an earlier one, which `placed` locates in `out`. `false`
/// when that occurrence would still be an error for argparse (a value outside the choices), so the line must stay as
/// written.
fn forget_earlier(opt: &Opt, placed: &mut Vec<(&Opt, usize)>, out: &mut Vec<OsString>) -> bool {
    let Some(at) = placed
        .iter()
        .position(|(other, _)| std::ptr::eq(*other, opt))
    else {
        return true;
    };
    let (_, start) = placed.remove(at);
    let width = if opt.takes == Takes::One { 2 } else { 1 };
    let valid = opt.choices.is_empty()
        || out
            .get(start + 1)
            .and_then(|word| word.to_str())
            .is_some_and(|word| opt.choices.contains(&word));
    if !valid {
        return false;
    }
    out.drain(start..start + width);
    for (_, later) in placed.iter_mut().filter(|(_, later)| *later > start) {
        *later -= width;
    }
    true
}

/// The long spelling of `opt` that `name` is, or an unambiguous prefix of.
fn spelling(opt: &Opt, name: &str) -> Option<&'static str> {
    let mut matches = opt
        .names
        .iter()
        .copied()
        .filter(|spelling| spelling.starts_with("--") && spelling.starts_with(name));
    let exact = opt.names.iter().copied().find(|spelling| *spelling == name);
    exact.or_else(|| matches.next().filter(|_| matches.next().is_none()))
}

/// Leaves the words from `at` on as they were written.
fn stop(args: &[OsString], at: usize, out: &mut Vec<OsString>) {
    out.extend_from_slice(&args[at..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canon(words: &[&str]) -> Vec<String> {
        let args: Vec<OsString> = words.iter().map(OsString::from).collect();
        canonical(&args)
            .into_iter()
            .map(|word| word.into_string().unwrap())
            .collect()
    }

    fn same(words: &[&str]) {
        assert_eq!(canon(words), words, "{words:?} must stay as written");
    }

    /// A corpus column as words: space separated, `''` standing for an empty word.
    fn argv(column: &str) -> Vec<&str> {
        column
            .split(' ')
            .map(|word| if word == "''" { "" } else { word })
            .collect()
    }

    /// The corpus `tests/architecture/test_cli_canonical_corpus.py` checks against argparse itself.
    #[test]
    fn the_shared_corpus_is_rewritten_as_argparse_reads_it() {
        let corpus = include_str!("../../../../tests/architecture/cli_canonical_corpus.tsv");
        let mut rows = 0;
        for line in corpus
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let (original, expected) = line.split_once('\t').expect("two columns");
            let words = argv(original);
            let want = argv(expected);
            assert_eq!(canon(&words), want, "{line}");
            rows += 1;
        }
        assert!(rows > 20, "the corpus was not read");
    }

    #[test]
    fn an_abbreviation_is_spelled_in_full() {
        assert_eq!(
            canon(&["remember", "--clai", "x", "--kin", "fact"]),
            ["remember", "--claim", "x", "--kind", "fact"]
        );
        assert_eq!(
            canon(&["confirm", "--glo", "a"]),
            ["confirm", "--global", "a"]
        );
    }

    #[test]
    fn an_equals_form_becomes_two_words() {
        assert_eq!(
            canon(&["remember", "--claim=x y", "--kind=fact"]),
            ["remember", "--claim", "x y", "--kind", "fact"]
        );
        assert_eq!(
            canon(&["remember", "--cla=x"]),
            ["remember", "--claim", "x"]
        );
    }

    #[test]
    fn a_number_python_reads_is_written_plainly_and_a_refused_one_stays() {
        for (value, plain) in [
            (" 5 ", "5"),
            ("+1_0", "10"),
            ("\u{0663}", "3"),
            ("0", "0"),
            ("x", "x"),
        ] {
            assert_eq!(canon(&["find", "--limit", value])[2], plain, "{value:?}");
        }
        assert_eq!(canon(&["search-eval", "--min", " 0_5 "])[2], "5");
        assert_eq!(canon(&["search-eval", "--min", "-1"])[2], "-1");
    }

    #[test]
    fn an_optional_or_several_valued_option_keeps_the_words_after_it() {
        assert_eq!(
            canon(&["rules", "--mor", "api", "--lay", "flat"]),
            ["rules", "--more", "api", "--layout", "flat"]
        );
        assert_eq!(canon(&["rules", "--more=api"]), ["rules", "--more", "api"]);
        assert_eq!(
            canon(&["rules", "--rea", "a", "b"]),
            ["rules", "--read", "a", "b"]
        );
        // `--read=a b` leaves `b` a stray word for argparse: it stays as written
        same(&["rules", "--read=a", "b"]);
        same(&["rules", "--more="]);
        // an option that takes one value reads `=` and an empty word alike
        assert_eq!(canon(&["remember", "--for="]), ["remember", "--for", ""]);
        assert_eq!(canon(&["remember", "--cla="]), ["remember", "--claim", ""]);
        assert_eq!(
            canon(&["remember", "--for=-1d"]),
            ["remember", "--for", "-1d"]
        );
        assert_eq!(
            canon(&["remember", "--for=-5"]),
            ["remember", "--for", "-5"]
        );
        assert_eq!(
            canon(&["curate", "apply", "--from=-"]),
            ["curate", "apply", "--from", "-"]
        );
    }

    #[test]
    fn a_separator_before_plain_words_is_dropped() {
        assert_eq!(
            canon(&["forget", "--", "two words"]),
            ["forget", "two words"]
        );
        assert_eq!(canon(&["forget", "--", ""]), ["forget", ""]);
        // a subcommand's positionals count from its own name
        assert_eq!(
            canon(&["projects", "add", "--", "x"]),
            ["projects", "add", "x"]
        );
        same(&["projects", "--", "add"]);
        same(&["projects", "add", "--"]);
        // a word that is not text stays for the parsers, with its `--`
        let args = [OsString::from("forget"), "--".into(), non_text()];
        assert_eq!(canonical(&args), args);
    }

    #[cfg(unix)]
    fn non_text() -> OsString {
        std::os::unix::ffi::OsStringExt::from_vec(vec![0xff])
    }

    #[cfg(windows)]
    fn non_text() -> OsString {
        std::os::windows::ffi::OsStringExt::from_wide(&[0xd800])
    }

    #[test]
    fn what_argparse_would_refuse_or_read_unclearly_stays() {
        // ambiguous (`--s` is `--source`, `--seen-on`)
        same(&["confirm", "--s", "x"]);
        // a flag given a value
        same(&["confirm", "--global=x"]);
        // a value that starts with a dash is written after its option: `usage::refused` has seen the line as written
        assert_eq!(
            canon(&["remember", "--claim=-x"]),
            ["remember", "--claim", "-x"]
        );
        // (an empty value of an option that takes one is `--claim ""`, in the test above)
        same(&["remember", "--claim", "-5"]);
        // an unknown option, a short option
        same(&["remember", "--bogus=x", "--clai", "y"]);
        same(&["remember", "-hx", "--clai", "y"]);
    }

    #[test]
    fn the_words_from_the_first_unmodelled_one_stay() {
        assert_eq!(
            canon(&["remember", "--clai", "x", "--", "--kin", "y"]),
            ["remember", "--claim", "x", "--", "--kin", "y"]
        );
        assert_eq!(
            canon(&["remember", "--clai", "x", "-5", "--kin", "y"]),
            ["remember", "--claim", "x", "-5", "--kind", "y"]
        );
        same(&["no-such-command", "--clai", "x"]);
        same(&[]);
    }

    #[test]
    fn the_root_option_and_the_subcommand_path_are_followed() {
        assert_eq!(
            canon(&["--ro", "/s", "synthesis", "split", "--hel"]),
            ["--root", "/s", "synthesis", "split", "--hel"]
        );
        assert_eq!(
            canon(&["--roo=/s", "memories", "--hel"]),
            ["--root=/s", "memories", "--hel"]
        );
        same(&["--root", "/s", "memories"]);
        same(&["--root=/s", "memories"]);
        same(&["--ro", "-x", "memories", "--hel"]);
    }

    #[test]
    fn a_table_with_its_own_rules_is_followed() {
        const fn opt(names: &'static [&'static str], takes: Takes) -> Opt {
            Opt {
                names,
                takes,
                choices: &[],
                value: Value::Text,
                repeat: if matches!(takes, Takes::Several) {
                    Repeat::Other
                } else {
                    Repeat::Last
                },
                required: false,
            }
        }
        static OPTIONS: [Opt; 3] = [
            opt(&["--claim"], Takes::One),
            opt(&["--clip"], Takes::Nothing),
            opt(&["--many"], Takes::Several),
        ];
        let node = |path, abbrev, subcommands| Node {
            path,
            abbrev,
            min_positionals: 0,
            max_positionals: None,
            positional_choices: &[],
            options: &OPTIONS,
            exclusive: &[],
            subcommands,
        };
        let table = [
            node("plain", false, &[]),
            node("group", true, &["leaf", "alias"]),
            node("group leaf", true, &[]),
            node("group alias", false, &[]),
        ];
        let run = |words: &[&str]| {
            let args: Vec<OsString> = words.iter().map(OsString::from).collect();
            canonical_in(&table, &args)
                .into_iter()
                .map(|word| word.into_string().unwrap())
                .collect::<Vec<_>>()
        };
        // no abbreviation where the parser forbids it, but the `=` form is read
        assert_eq!(run(&["plain", "--cla", "x"]), ["plain", "--cla", "x"]);
        assert_eq!(run(&["plain", "--claim=x"]), ["plain", "--claim", "x"]);
        // a subcommand and its alias are judged by their own parser
        assert_eq!(
            run(&["group", "leaf", "--cla", "x"]),
            ["group", "leaf", "--claim", "x"]
        );
        assert_eq!(
            run(&["group", "alias", "--cla", "x"]),
            ["group", "alias", "--cla", "x"]
        );
        // an option of several values keeps its words, and the walk goes on after them
        assert_eq!(
            run(&["group", "leaf", "--many", "x", "--cla", "y"]),
            ["group", "leaf", "--many", "x", "--claim", "y"]
        );
        // `--cl` is `--claim` or `--clip`
        assert_eq!(
            run(&["group", "leaf", "--cl", "x"]),
            ["group", "leaf", "--cl", "x"]
        );
        // a `--` goes where the command takes the words as positionals; not after an option that may own them, nor
        // before a subcommand name
        assert_eq!(run(&["plain", "--", "x"]), ["plain", "x"]);
        assert_eq!(run(&["group", "leaf", "--", "x"]), ["group", "leaf", "x"]);
        assert_eq!(
            run(&["plain", "--many", "--", "x"]),
            ["plain", "--many", "--", "x"]
        );
        assert_eq!(
            run(&["plain", "--many", "x", "--", "y"]),
            ["plain", "--many", "x", "--", "y"]
        );
        assert_eq!(run(&["group", "--", "leaf"]), ["group", "--", "leaf"]);
    }

    #[test]
    fn a_repeated_option_keeps_its_last_occurrence_as_argparse_does() {
        // a text option, spelled any way, and a flag
        assert_eq!(
            canon(&["remember", "--claim", "a", "--kind", "k", "--claim=b"]),
            ["remember", "--kind", "k", "--claim", "b"]
        );
        assert_eq!(
            canon(&[
                "remember", "--global", "--claim", "a", "--glo", "--claim", "b", "--claim", "c"
            ]),
            ["remember", "--global", "--claim", "c"]
        );
        // an option that appends keeps every occurrence
        assert_eq!(
            canon(&["remember", "--source", "a", "--source", "b"]),
            ["remember", "--source", "a", "--source", "b"]
        );
        // the repeat in another subcommand is no repeat
        assert_eq!(
            canon(&["synthesis", "new", "--title", "a", "--title", "b"]),
            ["synthesis", "new", "--title", "b"]
        );
        // an earlier value argparse would refuse still ends the line as written
        assert_eq!(
            canon(&["remember", "--outcome", "bogus", "--outcome", "seen"]),
            ["remember", "--outcome", "bogus", "--outcome", "seen"]
        );
        assert_eq!(
            canon(&["remember", "--outcome", "seen", "--outcome", "worked"]),
            ["remember", "--outcome", "worked"]
        );
    }
}
