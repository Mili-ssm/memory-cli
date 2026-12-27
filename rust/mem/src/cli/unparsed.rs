//! Why a command line its own parser does not read is handed to Python: argparse refuses it (only its wording is
//! left to Python, `ByteExact`) or accepts it in a form this port does not read (a gap, `Unported`).
//!
//! The options of every command come from [`super::options`], generated from Python's argparse parser. The
//! walk below follows argparse's own reading of the words (`_parse_optional`, `consume_optional`) as far as it is
//! certain: at the first word whose reading depends on something it does not model (a number such as `-1e3`, whitespace
//! other than a space, an option of an unusual count, an option-like word where a fixed count needs a value, a
//! short-option cluster) it stops and tells nothing, so a functional
//! gap never hides as byte-only. A repeated option is read like any other: argparse keeps its last value.

use super::UNPARSED;
use super::options::{NODES, Node, Opt, Takes, Value};
use super::usage_table::{self, WORDS};
use mem_core::memories::{Deferral, Kind, date_parses, span_parses};
use mem_core::py;
use std::ffi::OsStr;
use std::iter::Peekable;

const ABBREVIATED: &str = "an abbreviated option";
const EQUALS: &str = "an --opt=value form";
const DASH_VALUE: &str = "a value that starts with a dash";
/// `-` alone is no dash-led value (argparse reads it as a word): it is Python's standard input form, which a command
/// that has not ported the read hands over.
const STDIN_VALUE: &str = "a - value (standard input) this command does not read";
const SEPARATOR: &str = "a -- separator";
const REFUSED: &str = "an option argparse refuses";
const STRAY: &str = "an argument this command does not take";
const AMBIGUOUS: &str = "an ambiguous abbreviated option";
const NO_VALUE: &str = "a missing option value";
const BAD_CHOICE: &str = "an invalid choice";
const NO_REQUIRED: &str = "a missing required option";
const HELP: &str = "a help request";
const BAD_VALUE: &str = "a value argparse cannot convert";
const CONFLICT: &str = "options argparse allows only one of";
const FEW_WORDS: &str = "a missing positional argument";

/// Whether `why` says that the command's parser did not read the line.
pub(super) fn is_form(why: &str) -> bool {
    [
        UNPARSED,
        ABBREVIATED,
        EQUALS,
        DASH_VALUE,
        STDIN_VALUE,
        SEPARATOR,
        REFUSED,
        STRAY,
        AMBIGUOUS,
        NO_VALUE,
        BAD_CHOICE,
        NO_REQUIRED,
        HELP,
        BAD_VALUE,
        CONFLICT,
        FEW_WORDS,
    ]
    .contains(&why)
}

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

/// What argparse says to the command line `args` (the canonical spelling, as the commands read it), when it refuses
/// it for certain: the node that answers (`""` for the root parser) and the message, or the help of that node. `None`
/// for a line argparse accepts, or one whose reading is not certain.
pub(super) fn said<S: AsRef<OsStr>>(args: &[S]) -> Option<Said> {
    let words: Vec<&str> = args
        .iter()
        .map(|word| word.as_ref().to_str())
        .collect::<Option<_>>()?;
    if words.first() == Some(&"hook") {
        // the launcher runs `mem hook` before the parser: a hook never answers with usage text or exit 2
        return None;
    }
    let (command, rest) = match words.as_slice() {
        ["--root", _, command, rest @ ..] => (command, rest),
        [joined, command, rest @ ..] if joined.starts_with("--root=") => (command, rest),
        [command, rest @ ..] => (command, rest),
        [] => {
            return Some(Said::error(
                "",
                "the following arguments are required: command",
            ));
        }
    };
    if matches!(*command, "-h" | "--help") {
        return Some(Said::Help {
            path: String::new(),
        });
    }
    if find(NODES, command).is_none() {
        return (!is_option_like(command) && !command.is_empty()).then(|| invalid_command(command));
    }
    walk(NODES, &[command], rest)?.said
}

fn invalid_command(command: &str) -> Said {
    let choices: Vec<String> = usage_table::COMMANDS
        .iter()
        .map(|name| format!("'{name}'"))
        .collect();
    Said::error(
        "",
        format!(
            "argument command: invalid choice: '{command}' (choose from {})",
            choices.join(", ")
        ),
    )
}

/// What argparse prints for a refused line: the help of a parser (exit 0), or an error naming the parser whose usage
/// line comes first (`""` is the root parser, which reports the words no subparser could place).
pub(super) enum Said {
    Help { path: String },
    Error { path: String, message: String },
}

impl Said {
    fn error(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            path: path.into(),
            message: message.into(),
        }
    }
}

/// Why argparse refuses (or, with no `said`, accepts in a form the commands do not read) a line.
pub(super) struct Verdict {
    kind: Kind,
    why: &'static str,
    said: Option<Said>,
}

impl Verdict {
    fn refused(why: &'static str, said: Said) -> Self {
        Self {
            kind: Kind::ByteExact,
            why,
            said: Some(said),
        }
    }

    fn accepted(why: &'static str) -> Self {
        Self {
            kind: Kind::Unported,
            why,
            said: None,
        }
    }
}

fn classify(nodes: &[Node], path: &[&str], words: &[&str]) -> Option<(Kind, &'static str)> {
    let verdict = walk(nodes, path, words)?;
    Some((verdict.kind, verdict.why))
}

/// What argparse does with `words`, or `None` when that is not certain.
///
/// argparse refuses some words at once (a missing value, an invalid choice, an ambiguous abbreviation) and others
/// only after the whole line is read: an unknown option or a stray word is collected and rejected at the end, so a
/// `-h` or an immediate error later in the line still wins. Those deferred errors wait in `extras`; a gap after
/// one stops the walk, because what argparse does with the unread word is not known.
fn walk(nodes: &[Node], path: &[&str], words: &[&str]) -> Option<Verdict> {
    let mut node = find(nodes, &path.join(" "))?;
    let mut seen: Vec<&Opt> = Vec::new();
    let mut positionals = 0_usize;
    // an option followed a run of positionals: argparse has then given a `PATH...` its words
    let mut interrupted = false;
    let mut accepted: Option<&'static str> = None;
    let mut deferred: Option<&'static str> = None;
    // the words argparse could not place: it names them once the whole line is read
    let mut extras: Vec<String> = Vec::new();
    let mut rest = words.iter().copied().peekable();
    while let Some(word) = rest.next() {
        let verdict = if word == "--" {
            if node.subcommands.is_empty() && node.max_positionals == Some(0) {
                // argparse (3.12 and 3.15 alike) keeps the `--` and every word after it as arguments it does not
                // recognize: a refusal, not a separator it accepts
                deferred = deferred.or(Some(STRAY));
                extras.push(word.to_owned());
                extras.extend(rest.by_ref().map(str::to_owned));
                break;
            }
            // after it every word is a positional, whose choices the walk would have to check
            let judged = node
                .positional_choices
                .iter()
                .all(|choices| choices.is_empty());
            if deferred.is_some() || !judged || !node.subcommands.is_empty() {
                return match deferred {
                    None if judged => Some(Verdict::accepted(accepted.unwrap_or(SEPARATOR))),
                    _ => None,
                };
            }
            // the words after it count as positionals, so the checks after the walk still judge the line; a second
            // `--` is a word or is dropped, by the Python version
            let words_after: Vec<&str> = rest.by_ref().collect();
            if words_after.contains(&"--") {
                return None;
            }
            let before = positionals;
            positionals += words_after.len();
            if let Some(most) = node.max_positionals.filter(|most| positionals > *most) {
                deferred = Some(STRAY);
                let kept = most.saturating_sub(before);
                extras.extend(words_after.iter().skip(kept).map(|word| (*word).to_owned()));
            }
            accepted = accepted.or(Some(SEPARATOR));
            break;
        } else if !is_option_like(word) || as_value(node, word) == Some(true) {
            // a plain word, or a dash-led one argparse reads as a word too (a negative number, a space inside)
            if node.subcommands.is_empty() {
                // argparse checks a positional's choices as it reads the word, before anything that comes later
                let choices = node.positional_choices.get(positionals).copied();
                if let Some(list) = choices.filter(|list| !list.is_empty() && !list.contains(&word))
                {
                    return Some(refused_word(node, positionals, word, list));
                }
                positionals += 1;
                let run_over = interrupted && node.max_positionals.is_none();
                if run_over || node.max_positionals.is_some_and(|most| positionals > most) {
                    deferred = deferred.or(Some(STRAY));
                    extras.push(word.to_owned());
                }
                continue;
            }
            if !node.subcommands.contains(&word) {
                let dest = words_of(node).map_or("", |words| words.sub_dest);
                let message = format!("argument {dest}: {}", bad_choice(word, node.subcommands));
                return Some(Verdict::refused(
                    BAD_CHOICE,
                    Said::error(node.path, message),
                ));
            }
            node = find(nodes, &format!("{} {word}", node.path))?;
            seen.clear();
            continue;
        } else if is_unreadable(word) {
            return match deferred {
                Some(_) => None,
                None => accepted.map(Verdict::accepted),
            };
        } else {
            interrupted = node.min_positionals > 0 && positionals >= node.min_positionals;
            read_option(node, word, &mut rest)?
        };
        match verdict {
            Read::Refused(why, message) => return Some(refusal(node, why, message)),
            Read::Deferred(why) => {
                deferred = deferred.or(Some(why));
                extras.push(word.to_owned());
            }
            Read::Taken(opt, form) => {
                if let Some(other) = conflicts(node, opt, &seen) {
                    return Some(conflicting(node, opt, other));
                }
                accepted = accepted.or(form);
                seen.push(opt);
            }
        }
    }
    conclude(
        node,
        &seen,
        positionals,
        deferred.map(|why| (why, extras)),
        accepted,
    )
}

/// After the whole line is read argparse reports what is missing, and only then what it could not place.
fn conclude(
    node: &Node,
    seen: &[&Opt],
    positionals: usize,
    deferred: Option<(&'static str, Vec<String>)>,
    accepted: Option<&'static str>,
) -> Option<Verdict> {
    let missing = missing_words(node, seen, positionals);
    if !missing.is_empty() {
        let why = if missing.first().is_some_and(|name| name.starts_with('-')) {
            NO_REQUIRED
        } else {
            FEW_WORDS
        };
        let message = format!(
            "the following arguments are required: {}",
            missing.join(", ")
        );
        return Some(Verdict::refused(why, Said::error(node.path, message)));
    }
    if let Some((why, extras)) = deferred {
        let message = format!("unrecognized arguments: {}", extras.join(" "));
        return Some(Verdict::refused(why, Said::error("", message)));
    }
    accepted.map(Verdict::accepted)
}

/// What argparse says of an option it refuses (`why`; a help request prints the help of the parser).
fn refusal(node: &Node, why: &'static str, message: String) -> Verdict {
    let said = if why == HELP {
        Said::Help {
            path: node.path.to_owned(),
        }
    } else {
        Said::error(node.path, message)
    };
    Verdict::refused(why, said)
}

fn conflicting(node: &Node, opt: &Opt, other: &Opt) -> Verdict {
    let message = format!(
        "argument {}: not allowed with argument {}",
        opt.names.join("/"),
        other.names.join("/")
    );
    Verdict::refused(CONFLICT, Said::error(node.path, message))
}

/// A positional `word` outside the choices of the positional that reads it.
fn refused_word(node: &Node, at: usize, word: &str, choices: &[&str]) -> Verdict {
    let argument = words_of(node).and_then(|words| words.positionals.get(at));
    let name = argument.map_or("argument", |(token, _)| token);
    let message = format!("argument {name}: {}", bad_choice(word, choices));
    Verdict::refused(BAD_CHOICE, Said::error(node.path, message))
}

/// The words argparse reports as required and missing at the end of the line: options first (a required option is
/// named by its spellings), then the positionals not yet read, then the subcommand.
fn missing_words(node: &Node, seen: &[&Opt], positionals: usize) -> Vec<String> {
    let words = words_of(node);
    let mut missing: Vec<String> = Vec::new();
    if node.subcommands.is_empty() {
        missing.extend(
            node.options
                .iter()
                .filter(|opt| opt.required && !seen.iter().any(|taken| std::ptr::eq(*taken, *opt)))
                .map(|opt| opt.names.join("/")),
        );
        if positionals < node.min_positionals {
            let names = words.map_or(&[][..], |words| words.positionals);
            missing.extend((positionals..node.min_positionals).map(|at| {
                names
                    .get(at)
                    .map_or_else(|| "argument".to_owned(), |(token, _)| (*token).to_owned())
            }));
        }
    } else if let Some(words) = words.filter(|words| words.sub_required) {
        missing.push(words.sub_dest.to_owned());
    }
    missing
}

fn words_of(node: &Node) -> Option<&'static usage_table::Words> {
    WORDS.iter().find(|words| words.path == node.path)
}

/// argparse's `invalid choice: 'x' (choose from 'a', 'b')`.
fn bad_choice(value: &str, choices: &[&str]) -> String {
    let list: Vec<String> = choices.iter().map(|choice| format!("'{choice}'")).collect();
    format!(
        "invalid choice: '{value}' (choose from {})",
        list.join(", ")
    )
}

/// Whether `opt` belongs to one of the node's mutually exclusive groups with an option already read (a repeat of
/// the same option is no conflict).
fn conflicts<'o>(node: &Node, opt: &Opt, seen: &[&'o Opt]) -> Option<&'o Opt> {
    let group = |name: &str| {
        node.exclusive
            .iter()
            .position(|names| names.contains(&name))
    };
    let mine = opt.names.first().and_then(|name| group(name))?;
    seen.iter().copied().find(|other| {
        !std::ptr::eq(*other, opt) && other.names.first().and_then(|name| group(name)) == Some(mine)
    })
}

/// An option word as argparse splits it: the name and the value written after an `=`. A short option is split only
/// when the part before the `=` names one.
pub(super) fn split_equals<'w>(node: &Node, word: &'w str) -> (&'w str, Option<&'w str>) {
    match word.split_once('=') {
        Some((name, value)) if word.starts_with("--") || is_known(node, name) => {
            (name, Some(value))
        }
        _ => (word, None),
    }
}

fn is_known(node: &Node, name: &str) -> bool {
    node.options.iter().any(|opt| opt.names.contains(&name))
}

pub(super) fn find<'a>(nodes: &'a [Node], path: &str) -> Option<&'a Node> {
    nodes.iter().find(|node| node.path == path)
}

/// A dash-led word the walk cannot tell the reading of once [`as_value`] has not claimed it: a number of a shape the
/// Python versions read differently (`-1e3`, `-5x`), or a word with whitespace other than a space.
pub(super) fn is_unreadable(word: &str) -> bool {
    word.contains(char::is_whitespace)
        || word
            .chars()
            .nth(1)
            .is_some_and(|second| second.is_ascii_digit() || second == '.')
}

pub(super) fn is_option_like(word: &str) -> bool {
    word.starts_with('-') && word != "-"
}

enum Read<'a> {
    /// argparse errors out here, with this message (for a help request, none).
    Refused(&'static str, String),
    /// argparse collects the word and errors only after the whole line is read.
    Deferred(&'static str),
    /// The option the word names, and what argparse accepts it as besides the exact spelling.
    Taken(&'a Opt, Option<&'static str>),
}

/// Reads the option `word` (and the value after it, from `rest`); `None` when argparse's reading is not certain.
fn read_option<'n, 'w>(
    node: &'n Node,
    word: &str,
    rest: &mut Peekable<impl Iterator<Item = &'w str>>,
) -> Option<Read<'n>> {
    let (name, explicit) = split_equals(node, word);
    let (opt, abbreviated) = match resolve(node, name, word) {
        Resolved::One(opt, abbreviated) => (opt, abbreviated),
        Resolved::None => return Some(Read::Deferred(REFUSED)),
        Resolved::Many => return Some(Read::Refused(AMBIGUOUS, ambiguous(node, name))),
        Resolved::Unclear => return None,
    };
    let abbreviation = abbreviated.then_some(ABBREVIATED);
    let form = abbreviation.or(explicit.map(|_| EQUALS));
    match (opt.takes, explicit) {
        (Takes::Nothing | Takes::Help, Some(_)) => {
            let message = format!(
                "argument {}: ignored explicit argument '{}'",
                opt.names.join("/"),
                explicit.unwrap_or_default()
            );
            word.starts_with("--")
                .then_some(Read::Refused(REFUSED, message))
        }
        (Takes::Help, None) => Some(Read::Refused(HELP, String::new())),
        (Takes::Nothing, None) => Some(Read::Taken(opt, abbreviation)),
        (Takes::One, Some(value)) => taken_with(opt, value, form),
        // an `=` value is one word: fewer than a fixed count of two or more needs (a short option's is read another way)
        (Takes::Count(count), Some(_)) if count > 1 => {
            word.starts_with("--").then(|| no_value(opt))
        }
        (Takes::Count(_) | Takes::Optional | Takes::Several, Some(value)) => word
            .starts_with("--")
            .then(|| taken_all(opt, &[value], form))?,
        (Takes::Count(_) | Takes::Optional | Takes::Several, None) => {
            let values = take_values(node, opt.takes, rest)?;
            if values.len() < fewest_values(opt.takes) {
                return Some(no_value(opt));
            }
            taken_all(opt, &values, form)
        }
        (Takes::One, None) => {
            let Some(value) = rest.next() else {
                return Some(no_value(opt));
            };
            // a forgotten value must not be stored as `--`
            if value == "--" || !as_value(node, value)? {
                return Some(no_value(opt));
            }
            let why = match value {
                "-" => Some(STDIN_VALUE),
                _ => is_option_like(value).then_some(DASH_VALUE),
            };
            taken_with(opt, value, form.or(why))
        }
    }
}

fn no_value(opt: &Opt) -> Read<'_> {
    let count = match opt.takes {
        Takes::Count(1) | Takes::One => "expected one argument".to_owned(),
        Takes::Count(count) => format!("expected {count} arguments"),
        _ => "expected at least one argument".to_owned(),
    };
    Read::Refused(
        NO_VALUE,
        format!("argument {}: {count}", opt.names.join("/")),
    )
}

fn bad_value<'a>(opt: &Opt, value: &str, what: &str) -> Read<'a> {
    let message = format!("argument {}: {what}: '{value}'", opt.names.join("/"));
    Read::Refused(BAD_VALUE, message)
}

/// argparse's `ambiguous option: --x could match --xa, --xb`.
fn ambiguous(node: &Node, prefix: &str) -> String {
    let matches: Vec<&str> = node
        .options
        .iter()
        .flat_map(|opt| opt.names.iter().copied())
        .filter(|name| name.starts_with("--") && name.starts_with(prefix))
        .collect();
    format!(
        "ambiguous option: {prefix} could match {}",
        matches.join(", ")
    )
}

/// The fewest and most words an option takes: a fixed count that many, `?` up to one, `+` one or more.
fn fewest_values(takes: Takes) -> usize {
    match takes {
        Takes::Count(count) => count,
        Takes::Several => 1,
        _ => 0,
    }
}

/// The words after an option that takes several (`rest` is left after them): a fixed count takes that many, `?` the
/// first word, `+` every word, as long as it is not an option; fewer follow when the line ends or an option comes
/// (argparse then refuses, see [`fewest_values`]). `None` when the reading is not certain: Python 3.15 takes an
/// option-like word as a value a fixed count needs, older versions refuse.
fn take_values<'w>(
    node: &Node,
    takes: Takes,
    rest: &mut Peekable<impl Iterator<Item = &'w str>>,
) -> Option<Vec<&'w str>> {
    let most = match takes {
        Takes::Count(count) => count,
        Takes::Optional => 1,
        _ => usize::MAX,
    };
    let mut values = Vec::new();
    while values.len() < most {
        let Some(&value) = rest.peek() else { break };
        if !as_value(node, value)? {
            if matches!(takes, Takes::Count(_)) {
                return None;
            }
            break;
        }
        values.push(value);
        rest.next();
    }
    Some(values)
}

/// Every value of an option read; the first one argparse refuses, or the classifier cannot read, decides.
fn taken_all<'a>(opt: &'a Opt, values: &[&str], form: Option<&'static str>) -> Option<Read<'a>> {
    let form = form.or(values
        .iter()
        .any(|value| is_option_like(value))
        .then_some(DASH_VALUE));
    for value in values {
        match taken_with(opt, value, form)? {
            Read::Taken(..) => {}
            refused => return Some(refused),
        }
    }
    Some(Read::Taken(opt, form))
}

/// Whether argparse reads `word`, the word after an option that takes one value, as that value (`true`) or as another
/// option (`false`: "expected one argument"); `None` when that is not certain. A word that starts with no dash (or
/// is `-`) is a value whatever it holds; a dash-led word is one only when it names no option or abbreviation of
/// one and is a whole negative number (`-5`, `-.5`, `-1.5`: every Python version reads these alike) or holds a
/// space.
pub(super) fn as_value(node: &Node, word: &str) -> Option<bool> {
    if word == "--" {
        return None;
    }
    if !is_option_like(word) {
        return Some(true);
    }
    let (name, _) = split_equals(node, word);
    match resolve(node, name, word) {
        Resolved::None => {}
        Resolved::One(..) | Resolved::Many => return Some(false),
        Resolved::Unclear => return None,
    }
    if !is_option(word) {
        return Some(true);
    }
    if !word.is_ascii() && word.contains(char::is_numeric) {
        return None; // perhaps a number in the digits of another script
    }
    // a number of another shape (`-1e3`) is read differently by the Python versions, other whitespace is not a space
    (!is_unreadable(word)).then_some(false)
}

/// Whether a command's own parser takes `word` for an option (or the `--` separator) where it could be a positional:
/// dash-led, and neither a negative number nor a word with a space, which argparse reads as plain words. A value needs
/// no such test: [`super::usage::refused`] has refused the line that gives an option where a value belongs.
pub(super) fn is_option(word: &str) -> bool {
    is_option_like(word) && !word.contains(' ') && !is_negative_number(word)
}

/// `-5`, `-.5`, `-1.5`: the negative numbers argparse reads as values in every version.
pub(super) fn is_negative_number(word: &str) -> bool {
    let Some(number) = word.strip_prefix('-') else {
        return false;
    };
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    match number.split_once('.') {
        Some((whole, fraction)) => digits(whole) && !fraction.is_empty() && digits(fraction),
        None => !number.is_empty() && digits(number),
    }
}

fn taken_with<'a>(opt: &'a Opt, value: &str, form: Option<&'static str>) -> Option<Read<'a>> {
    if !opt.choices.is_empty() && !opt.choices.contains(&value) {
        let message = format!(
            "argument {}: {}",
            opt.names.join("/"),
            super::unparsed::bad_choice(value, opt.choices)
        );
        return Some(Read::Refused(BAD_CHOICE, message));
    }
    match (opt.value, whole_number(value)) {
        (Value::Date, _) if !date_parses(value) => {
            Some(bad_value(opt, value, "use a real date as YYYY-MM-DD"))
        }
        (Value::Span, _) if !span_parses(value) => Some(bad_value(
            opt,
            value,
            "use <N>d, none or default, with N a whole number of days from 1 to 36500",
        )),
        // a non-ASCII digit or space is `float`'s to judge
        (Value::Float, _) if !value.is_ascii() => None,
        (Value::Float, _) if py::float(value).is_none() => {
            Some(bad_value(opt, value, "invalid float value"))
        }
        (Value::Int, Some(false)) => Some(bad_value(opt, value, "invalid int value")),
        (Value::IntFrom(_, name, _), Some(false)) => {
            Some(bad_value(opt, value, &format!("invalid {name} value")))
        }
        (Value::Int | Value::IntFrom(..), None) => None,
        (Value::IntFrom(least, _, message), Some(true)) => {
            let number = value.replace('_', "").parse::<i128>().ok()?;
            Some(if number < i128::from(least) {
                Read::Refused(
                    BAD_VALUE,
                    format!("argument {}: {message}", opt.names.join("/")),
                )
            } else {
                Read::Taken(opt, form)
            })
        }
        _ => Some(Read::Taken(opt, form)),
    }
}

/// Whether Python's `int(value)` reads `value`: `None` when that is not certain (a non-ASCII digit or space).
fn whole_number(value: &str) -> Option<bool> {
    if !value.is_ascii() || value.contains(char::is_whitespace) {
        return None;
    }
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    // digits, with single underscores between two of them
    let ok = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_');
    Some(ok)
}

pub(super) enum Resolved<'a> {
    /// The option, and whether the word was an abbreviation of it.
    One(&'a Opt, bool),
    None,
    Many,
    Unclear,
}

/// argparse's `_parse_optional`: an exact option string (`name`, the part before an `=` that names an option, or
/// the whole `word`), else the options whose long spelling starts with the word.
pub(super) fn resolve<'a>(node: &'a Node, name: &str, word: &str) -> Resolved<'a> {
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
    use super::super::options::Repeat;
    use super::*;

    /// `is_negative_number` holds only while no parser has an option argparse calls negative-number-like
    /// (`_has_negative_number_optionals`: `-\.?\d` from Python 3.14, `^-\d+$|^-\d*\.\d+$` before): with one,
    /// argparse reads `-5` as an option, so a new such option must come with a change to that rule.
    #[test]
    fn no_parser_has_an_option_that_looks_like_a_negative_number() {
        for node in NODES {
            for name in node.options.iter().flat_map(|opt| opt.names) {
                let rest = name.strip_prefix('-').unwrap_or("");
                let rest = rest.strip_prefix('.').unwrap_or(rest);
                assert!(
                    !rest.starts_with(|c: char| c.is_ascii_digit()),
                    "{} has {name}: revisit is_negative_number",
                    node.path
                );
            }
        }
    }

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
            value: Value::Text,
            repeat: Repeat::Other,
            required,
        }
    }

    static OPTIONS: [Opt; 11] = [
        opt(&["-h", "--help"], Takes::Help, &[], false),
        opt(&["--claim"], Takes::One, &[], true),
        opt(&["--clip"], Takes::Nothing, &[], false),
        opt(&["--level"], Takes::One, &["low", "high"], false),
        opt(&["--hook"], Takes::Nothing, &[], false),
        opt(&["--one"], Takes::Count(1), &[], false),
        opt(&["-n"], Takes::One, &[], false),
        opt(&["--pair"], Takes::Count(2), &[], false),
        opt(&["--maybe"], Takes::Optional, &[], false),
        opt(&["--some"], Takes::Several, &[], false),
        Opt {
            names: &["--num"],
            takes: Takes::One,
            choices: &[],
            value: Value::Int,
            repeat: Repeat::Other,
            required: false,
        },
    ];
    static NODE: [Node; 6] = [
        Node {
            path: "demo",
            abbrev: true,
            min_positionals: 0,
            max_positionals: Some(0),
            positional_choices: &[],
            options: &OPTIONS,
            exclusive: &[&["--clip", "--hook"]],
            subcommands: &[],
        },
        Node {
            path: "word",
            abbrev: true,
            min_positionals: 0,
            max_positionals: None,
            positional_choices: &[],
            options: &OPTIONS,
            exclusive: &[],
            subcommands: &[],
        },
        Node {
            path: "pair",
            abbrev: true,
            min_positionals: 2,
            max_positionals: Some(2),
            positional_choices: &[],
            options: &OPTIONS,
            exclusive: &[],
            subcommands: &[],
        },
        Node {
            path: "choice",
            abbrev: true,
            min_positionals: 0,
            max_positionals: Some(1),
            positional_choices: &[&["apply"]],
            options: &OPTIONS,
            exclusive: &[],
            subcommands: &[],
        },
        Node {
            path: "group",
            abbrev: true,
            min_positionals: 0,
            max_positionals: Some(0),
            positional_choices: &[],
            options: &[],
            exclusive: &[],
            subcommands: &["leaf"],
        },
        Node {
            path: "group leaf",
            abbrev: false,
            min_positionals: 0,
            max_positionals: Some(0),
            positional_choices: &[],
            options: &OPTIONS,
            exclusive: &[],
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
        assert_eq!(word(&["--claim", "x", "--", "y"]), unported(SEPARATOR));
        // a command with no positionals gets no separator: argparse refuses the `--` itself
        let refused = Some((Kind::ByteExact, STRAY));
        assert_eq!(demo(&["--cla=x", "--"]), refused);
        assert_eq!(demo(&["--claim", "x", "--"]), refused);
    }

    fn word(words: &[&str]) -> Option<(Kind, &'static str)> {
        verdict(&["word"], words)
    }

    #[test]
    fn the_word_after_an_option_is_its_value_when_argparse_reads_it_so() {
        let unported = |why| Some((Kind::Unported, why));
        // a value with spaces, however it starts, and a whole negative number
        assert_eq!(demo(&["--claim", "two words"]), None);
        assert_eq!(demo(&["--claim", "-a b"]), unported(DASH_VALUE));
        assert_eq!(demo(&["--claim", "-"]), unported(STDIN_VALUE));
        assert_eq!(demo(&["--claim", "-5"]), unported(DASH_VALUE));
        assert_eq!(demo(&["--claim", "-.5"]), unported(DASH_VALUE));
        assert_eq!(demo(&["--claim", "-1.5"]), unported(DASH_VALUE));
        // a dash-led word with no space is another option
        assert_eq!(demo(&["--claim", "-x"]), Some((Kind::ByteExact, NO_VALUE)));
        assert_eq!(
            demo(&["--claim", "--nope"]),
            Some((Kind::ByteExact, NO_VALUE))
        );
        // one that names or abbreviates an option before an `=` is that option, spaces after it or not
        assert_eq!(
            demo(&["--claim", "--clip=x y"]),
            Some((Kind::ByteExact, NO_VALUE))
        );
        assert_eq!(demo(&["--claim", "--clip x"]), unported(DASH_VALUE));
        // a number of another shape, or another kind of whitespace, depends on the Python version
        assert_eq!(demo(&["--claim", "-5x"]), None);
        assert_eq!(demo(&["--claim", "-a\tb"]), None);
    }

    #[test]
    fn a_dash_led_word_that_is_a_value_is_a_positional_word() {
        let byte = |why| Some((Kind::ByteExact, why));
        // a command with no positional refuses it at the end of the line, so a later help request still wins
        let claimed = |words: &[&str]| demo(&[&["--claim", "x"][..], words].concat());
        assert_eq!(claimed(&["-5"]), byte(STRAY));
        assert_eq!(claimed(&["-.5"]), byte(STRAY));
        assert_eq!(claimed(&["-a b"]), byte(STRAY));
        assert_eq!(claimed(&["--clip x"]), byte(STRAY));
        assert_eq!(demo(&["-5", "-h"]), byte(HELP));
        assert_eq!(claimed(&["--bogus", "-5"]), byte(REFUSED));
        // one that fits is argparse's to accept
        assert_eq!(word(&["--claim", "x", "-5"]), None);
        assert_eq!(pair(&["--claim", "x", "-5"]), byte(FEW_WORDS));
        assert_eq!(pair(&["--claim", "x", "-5", "-1.5"]), None);
        assert_eq!(pair(&["--claim", "x", "-5", "b", "-.5"]), byte(STRAY));
        assert_eq!(verdict(&["group"], &["-5"]), byte(BAD_CHOICE));
        // the shapes the Python versions read differently stay open
        assert_eq!(demo(&["-5x"]), None);
        assert_eq!(demo(&["-1e3"]), None);
        assert_eq!(demo(&["-a\tb"]), None);
    }

    #[test]
    fn an_option_with_a_fixed_count_takes_that_many_values() {
        let byte = |why| Some((Kind::ByteExact, why));
        let go = |words: &[&str]| demo(&[&["--claim", "x"][..], words].concat());
        assert_eq!(go(&["--pair", "a", "b", "--bogus"]), byte(REFUSED));
        assert_eq!(go(&["--pair", "a", "-5", "--bogus"]), byte(REFUSED));
        assert_eq!(go(&["--pair", "a b", "-a b", "stray"]), byte(STRAY));
        assert_eq!(go(&["--pair", "a", "b"]), None);
        assert_eq!(go(&["--pair"]), byte(NO_VALUE));
        assert_eq!(go(&["--pair", "a"]), byte(NO_VALUE));
        // an option-like word where a value is needed: Python 3.15 takes it as the value, older versions refuse
        assert_eq!(go(&["--pair", "a", "--clip"]), None);
        assert_eq!(go(&["--pair", "--clip", "a"]), None);
        // an `=` value is one word where two are needed
        assert_eq!(go(&["--pair=a", "b"]), byte(NO_VALUE));
        assert_eq!(go(&["--pair", "a", "--"]), None);
        assert_eq!(go(&["--pair", "a", "-5x"]), None);
    }

    #[test]
    fn an_option_with_an_optional_value_takes_the_next_word_unless_it_is_an_option() {
        let byte = |why| Some((Kind::ByteExact, why));
        let go = |words: &[&str]| demo(&[&["--claim", "x"][..], words].concat());
        // the word after it is its value, so a command with no positional does not see it as stray
        assert_eq!(go(&["--maybe", "topic", "--bogus"]), byte(REFUSED));
        assert_eq!(go(&["--maybe", "--bogus"]), byte(REFUSED));
        assert_eq!(go(&["--maybe", "-5"]), Some((Kind::Unported, DASH_VALUE)));
        assert_eq!(go(&["--maybe"]), None);
        assert_eq!(go(&["--maybe", "a", "b"]), byte(STRAY));
        assert_eq!(go(&["--maybe", "--clip", "b"]), byte(STRAY));
        assert_eq!(go(&["--maybe=a", "b"]), byte(STRAY));
        assert_eq!(go(&["--maybe", "--"]), None);
        assert_eq!(go(&["--maybe", "-5x"]), None);
    }

    #[test]
    fn an_option_with_several_values_takes_every_following_word_that_is_not_an_option() {
        let byte = |why| Some((Kind::ByteExact, why));
        let go = |words: &[&str]| demo(&[&["--claim", "x"][..], words].concat());
        assert_eq!(go(&["--some", "a", "b", "c"]), None);
        assert_eq!(go(&["--some", "a", "b", "--bogus"]), byte(REFUSED));
        assert_eq!(
            go(&["--some", "a", "-5", "--clip"]),
            Some((Kind::Unported, DASH_VALUE))
        );
        assert_eq!(go(&["--some"]), byte(NO_VALUE));
        assert_eq!(go(&["--some", "--clip"]), byte(NO_VALUE));
        assert_eq!(go(&["--some=a", "b"]), byte(STRAY));
        assert_eq!(go(&["--some", "a", "--"]), None);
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
    fn an_unknown_option_or_stray_word_waits_for_the_rest_of_the_line() {
        let byte = |why| Some((Kind::ByteExact, why));
        assert_eq!(demo(&["--bogus", "-h"]), byte(HELP));
        assert_eq!(demo(&["stray", "--help"]), byte(HELP));
        assert_eq!(demo(&["--bogus", "--claim"]), byte(NO_VALUE));
        assert_eq!(demo(&["--bogus", "--cl"]), byte(AMBIGUOUS));
        assert_eq!(demo(&["--bogus", "--level", "mid"]), byte(BAD_CHOICE));
        assert_eq!(demo(&["--bogus", "--clip=x"]), byte(REFUSED));
        // a word argparse reads in an unknown way after the error leaves the outcome open
        assert_eq!(demo(&["--bogus", "--claim", "-1e3"]), None);
        assert_eq!(demo(&["--bogus", "-5x"]), None);
        assert_eq!(word(&["--bogus", "--"]), None);
        // nothing after the error can print help
        assert_eq!(demo(&["--bogus", "--claim", "x"]), byte(REFUSED));
        assert_eq!(demo(&["--bogus", "--claim", "-5"]), byte(REFUSED));
        assert_eq!(
            demo(&["--claim", "x", "--bogus", "--", "-h"]),
            byte(REFUSED)
        );
    }

    #[test]
    fn a_word_is_stray_only_where_the_command_takes_no_positional() {
        assert_eq!(
            demo(&["--claim", "x", "foo"]),
            Some((Kind::ByteExact, STRAY))
        );
        assert_eq!(
            demo(&["--claim", "x", "--", "foo"]),
            Some((Kind::ByteExact, STRAY))
        );
        assert_eq!(demo(&["foo", "-h"]), Some((Kind::ByteExact, HELP)));
        assert_eq!(word(&["--claim", "x", "foo"]), None);
        assert_eq!(
            demo(&["--claim", "x", "foo", "--cli"]),
            Some((Kind::ByteExact, STRAY))
        );
    }

    #[test]
    fn an_error_read_before_a_trailing_separator_is_byte_only() {
        assert_eq!(demo(&["--clip=x", "--"]), Some((Kind::ByteExact, REFUSED)));
        assert_eq!(
            demo(&["--claim", "x", "--bogus", "--"]),
            Some((Kind::ByteExact, REFUSED))
        );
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
        assert_eq!(
            verdict(&["group", "leaf"], &["--claim", "x", "--bogus"]),
            refused(REFUSED)
        );
        assert_eq!(
            verdict(&["group"], &["--bogus", "leaf", "-h"]),
            refused(HELP)
        );
    }

    #[test]
    fn a_separator_or_a_dash_led_word_in_place_of_a_value_is_a_missing_value() {
        for word in ["--", "-x", "-\u{e9}"] {
            let refused = Some((Kind::ByteExact, NO_VALUE));
            assert_eq!(demo(&["--claim", word]), refused, "{word}");
        }
    }

    #[test]
    fn what_argparse_reads_in_a_way_not_modelled_is_not_told() {
        assert_eq!(demo(&["--claim", "x"]), None);
        assert_eq!(demo(&["--claim", "a b", "-5x"]), None);
        assert_eq!(demo(&["-n5"]), None);
        assert_eq!(demo(&["-hx"]), None);
        assert_eq!(demo(&["--claim", "-\u{663}"]), None);
        assert_eq!(verdict(&["missing"], &["--x"]), None);
        assert_eq!(
            demo(&["--claim", "x", "--hoo"]),
            Some((Kind::Unported, ABBREVIATED))
        );
    }

    fn pair(words: &[&str]) -> Option<(Kind, &'static str)> {
        verdict(&["pair"], words)
    }

    #[test]
    fn a_wrong_number_of_positional_words_is_byte_only() {
        let byte = |why| Some((Kind::ByteExact, why));
        let need = ["--claim", "x"];
        let with = |words: &[&str]| pair(&[&need[..], words].concat());
        assert_eq!(with(&[]), byte(FEW_WORDS));
        assert_eq!(with(&["a"]), byte(FEW_WORDS));
        assert_eq!(with(&["a", "--clip"]), byte(FEW_WORDS));
        assert_eq!(with(&["a", "b", "c"]), byte(STRAY));
        assert_eq!(with(&["a", "--clip", "b", "c"]), byte(STRAY));
        // a fitting count is argparse's to accept; a later help request still wins
        assert_eq!(with(&["a", "b"]), None);
        assert_eq!(with(&["a", "b", "c", "-h"]), byte(HELP));
        // `word` takes any number
        assert_eq!(word(&["--claim", "x"]), None);
    }

    fn choice(words: &[&str]) -> Option<(Kind, &'static str)> {
        verdict(&["choice"], words)
    }

    #[test]
    fn a_positional_outside_its_choices_is_refused_where_it_is_read() {
        let byte = |why| Some((Kind::ByteExact, why));
        // dash-led words that are values are positionals too, and so is a word after an abbreviated option
        assert_eq!(choice(&["-5", "--cli"]), byte(BAD_CHOICE));
        assert_eq!(choice(&["--cli", "-5"]), byte(BAD_CHOICE));
        assert_eq!(choice(&["a"]), byte(BAD_CHOICE));
        assert_eq!(choice(&["--bogus", "a"]), byte(BAD_CHOICE));
        assert_eq!(choice(&["a", "b"]), byte(BAD_CHOICE));
        // the word is read before a later help request, and a help request before it wins
        assert_eq!(choice(&["-5", "-h"]), byte(BAD_CHOICE));
        assert_eq!(choice(&["-h", "-5"]), byte(HELP));
        // a word inside the choices is argparse's to accept; one too many is stray
        assert_eq!(choice(&["apply", "--claim", "x"]), None);
        assert_eq!(choice(&["--claim", "x", "apply", "b"]), byte(STRAY));
        // after a separator every word is a positional the walk does not check
        assert_eq!(choice(&["--", "a"]), None);
        assert_eq!(choice(&["--clip", "--", "apply"]), None);
    }

    #[test]
    fn a_missing_argument_is_reported_before_one_argparse_cannot_place() {
        let byte = |why| Some((Kind::ByteExact, why));
        assert_eq!(demo(&["--bogus"]), byte(NO_REQUIRED));
        assert_eq!(demo(&["stray"]), byte(NO_REQUIRED));
        assert_eq!(demo(&["--claim", "x", "--bogus"]), byte(REFUSED));
        assert_eq!(pair(&["--claim", "x", "--bogus"]), byte(FEW_WORDS));
        assert_eq!(pair(&["--bogus", "a", "b", "c"]), byte(NO_REQUIRED));
        // an error read at once still comes first
        assert_eq!(demo(&["--bogus", "--level", "mid"]), byte(BAD_CHOICE));
    }

    #[test]
    fn an_option_of_one_value_in_a_list_takes_its_equals_form() {
        let go = |words: &[&str]| demo(&[&["--claim", "x"][..], words].concat());
        // nargs=1 gives a list of one: `--one=x` is that value, `--pair=a` is one of two
        assert_eq!(go(&["--one=x"]), Some((Kind::Unported, EQUALS)));
        assert_eq!(go(&["--one", "x"]), None);
        assert_eq!(go(&["--one=x", "y"]), Some((Kind::ByteExact, STRAY)));
        assert_eq!(go(&["--on=x"]), Some((Kind::Unported, ABBREVIATED)));
        assert_eq!(go(&["--one"]), Some((Kind::ByteExact, NO_VALUE)));
        assert_eq!(go(&["--pair=a"]), Some((Kind::ByteExact, NO_VALUE)));
    }

    #[test]
    fn options_of_one_exclusive_group_refuse_each_other() {
        let byte = |why| Some((Kind::ByteExact, why));
        assert_eq!(demo(&["--claim", "x", "--clip", "--hook"]), byte(CONFLICT));
        assert_eq!(demo(&["--claim", "x", "--hook", "--clip"]), byte(CONFLICT));
        // the same option twice, or one of the group alone, is no conflict
        assert_eq!(demo(&["--claim", "x", "--clip", "--clip"]), None);
        assert_eq!(demo(&["--claim", "x", "--hook"]), None);
    }

    #[test]
    fn a_value_that_is_not_a_whole_number_is_byte_only() {
        let byte = |why| Some((Kind::ByteExact, why));
        for bad in ["abc", "1.5", "", "1__0", "_1", "1_", "+-1", "0x10"] {
            assert_eq!(
                demo(&["--claim", "x", &format!("--num={bad}")]),
                byte(BAD_VALUE),
                "{bad}"
            );
        }
        for good in ["5", "+5", "05", "1_0"] {
            assert_eq!(demo(&["--claim", "x", "--num", good]), None, "{good}");
        }
        // Python also reads other digits and surrounding spaces: not told
        assert_eq!(demo(&["--claim", "x", "--num=\u{663}"]), None);
        assert_eq!(demo(&["--claim", "x", "--num= 5"]), None);
    }

    #[test]
    fn a_number_below_the_bound_of_its_type_is_refused() {
        let line = |words: &[&str]| unparsed(&["find"], words);
        for bad in [&["--limit", "-5"][..], &["--limit", "0"], &["--limit=-1"]] {
            let held = line(bad);
            assert_eq!(
                (held.kind, &*held.why),
                (Kind::ByteExact, BAD_VALUE),
                "{bad:?}"
            );
        }
        let held = line(&["--limit", "1_0", "--bogus"]);
        assert_eq!((held.kind, &*held.why), (Kind::ByteExact, REFUSED));
        // a number inside the bound is accepted: the line is a gap
        assert_eq!(line(&["--limit", "3"]).kind, Kind::Unported);
        assert_eq!(line(&["--limit", "-5", "--bogus"]).why, BAD_VALUE);
    }

    #[test]
    fn a_custom_type_function_keeps_its_own_refusal_message() {
        let said = |words: &[&str]| match super::said(words) {
            Some(Said::Error { message, .. }) => message,
            _ => String::new(),
        };
        // `_limit` and `_offset` of `memory_cli.mem`
        assert_eq!(
            said(&["find", "--limit", "0"]),
            "argument --limit: must be >= 1"
        );
        assert_eq!(
            said(&["find", "--limit", "x"]),
            "argument --limit: invalid _limit value: 'x'"
        );
        assert_eq!(
            said(&["find", "--offset", "-1"]),
            "argument --offset: must be >= 0"
        );
        // `_non_negative` of `memories`; a plain `int` keeps argparse's own wording
        assert_eq!(
            said(&["memories", "--limit", "-1"]),
            "argument --limit: must be 0 or more"
        );
        assert_eq!(
            said(&["memories", "--limit", "x"]),
            "argument --limit: invalid _non_negative value: 'x'"
        );
        assert_eq!(
            said(&["history", "-n", "x"]),
            "argument -n: invalid int value: 'x'"
        );
    }

    #[test]
    fn a_dash_value_is_judged_against_the_options_of_its_command() {
        let is_dash_value = |path: &str, word| {
            is_option_like(word)
                && find(NODES, path).is_some_and(|node| as_value(node, word) == Some(true))
        };
        let value = |word| is_dash_value("remember", word);
        assert!(value("-5") && value("-.5") && value("--claim x") && value("-m x"));
        assert!(
            !value("-") && !value("-x") && !value("--kind") && !value("--cl") && !value("-h x")
        );
        // `history commit` has `-m`: a spelling the command owns is not a value
        assert!(!is_dash_value("history commit", "-m"));
        assert!(!is_dash_value("history commit", "-m x"));
        assert!(!is_dash_value("nope", "-5"));
    }

    #[test]
    fn an_unclear_call_keeps_the_unported_fallback() {
        let held = unparsed(&["find"], &["--limit", "-5x"]);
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
            real(&["show"], &["x", "--nope"]),
            Some((Kind::ByteExact, REFUSED))
        );
    }

    /// The corpus `tests/architecture/test_cli_unparsed_corpus.py` checks against argparse itself.
    #[test]
    fn the_shared_corpus_gets_the_verdicts_argparse_justifies() {
        let corpus = include_str!("../../../../tests/architecture/cli_unparsed_corpus.tsv");
        let reasons = [
            ("abbreviated", ABBREVIATED),
            ("equals", EQUALS),
            ("dash_value", DASH_VALUE),
            ("separator", SEPARATOR),
            ("refused", REFUSED),
            ("ambiguous", AMBIGUOUS),
            ("no_value", NO_VALUE),
            ("bad_choice", BAD_CHOICE),
            ("no_required", NO_REQUIRED),
            ("help", HELP),
            ("stray", STRAY),
            ("few_words", FEW_WORDS),
            ("conflict", CONFLICT),
            ("bad_value", BAD_VALUE),
            ("unparsed", UNPARSED),
        ];
        let mut rows = 0;
        for line in corpus
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let [path, argv, kind, reason] = line.split('\t').collect::<Vec<_>>()[..] else {
                panic!("a corpus row has four columns: {line}");
            };
            let kind = match kind {
                "byte-exact" => Kind::ByteExact,
                "unported" => Kind::Unported,
                other => panic!("unknown kind {other}"),
            };
            let reason = reasons.iter().find(|(key, _)| *key == reason).unwrap().1;
            let path: Vec<&str> = path.split(' ').collect();
            let argv: Vec<String> = argv
                .split(' ')
                .filter(|word| !word.is_empty())
                .map(|word| word.replace("\\s", " "))
                .collect();
            let held = unparsed(&path, &argv);
            assert_eq!((held.kind, held.why.as_ref()), (kind, reason), "{line}");
            rows += 1;
        }
        assert!(rows > 20, "the corpus was not read");
    }

    /// A path typed wrong at a call site would silently turn the classification off.
    #[test]
    fn every_call_site_names_a_command_the_table_knows() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src];
        let (mut sites, mut bad) = (0, Vec::new());
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            // this file only names the call in its own text
            if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("cli/unparsed.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for call in text.split(".or_unparsed(&[").skip(1) {
                let Some((list, _)) = call.split_once(']') else {
                    continue;
                };
                sites += 1;
                for path_words in call_paths(list, &text) {
                    if find(NODES, &path_words).is_none() {
                        bad.push(format!("{}: {path_words}", path.display()));
                    }
                }
            }
        }
        assert!(sites >= 34, "only {sites} call sites found");
        assert!(bad.is_empty(), "paths the table lacks: {bad:?}");
    }

    /// The command paths one call names: its literals, or the file's `COMMANDS` / `COMMAND` for `command`.
    fn call_paths(list: &str, file: &str) -> Vec<String> {
        let words: Vec<&str> = list.split(',').map(str::trim).collect();
        if let [name @ ("command" | "COMMAND")] = words[..] {
            let marker = if name == "command" {
                "const COMMANDS"
            } else {
                "const COMMAND:"
            };
            let declared = file
                .split(marker)
                .nth(1)
                .unwrap()
                .split_once('=')
                .unwrap()
                .1
                .split(';')
                .next()
                .unwrap();
            return declared
                .split('"')
                .skip(1)
                .step_by(2)
                .map(String::from)
                .collect();
        }
        vec![
            words
                .iter()
                .map(|w| w.trim_matches('"'))
                .collect::<Vec<_>>()
                .join(" "),
        ]
    }

    #[test]
    fn a_value_a_converter_refuses_is_refused() {
        for refused in [
            &["remember", "--for", "0d"][..],
            &["remember", "--for", ""],
            &["remember", "--for=-1d"],
            &["remember", "--for", "36501d"],
            &["remember", "--seen-on", "2026-02-30"],
            &["remember", "--valid-until", " 2026-01-01"],
            &["settle", "due", "--minutes", "1__0"],
        ] {
            let why = unparsed(&[refused[0]], &refused[1..]);
            assert_eq!(
                (why.kind, &*why.why),
                (Kind::ByteExact, BAD_VALUE),
                "{refused:?}"
            );
        }
        for read in [
            &["remember", "--for", "36500d", "--bogus"][..],
            &["remember", "--seen-on", "2026-02-28", "--bogus"],
            &["settle", "due", "--minutes", " 1_0 ", "--bogus"],
        ] {
            assert_ne!(
                &*unparsed(&[read[0]], &read[1..]).why,
                BAD_VALUE,
                "{read:?}"
            );
        }
    }
}
