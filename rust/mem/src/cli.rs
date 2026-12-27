//! What the native commands share: the top-level command line (`[--root ROOT] COMMAND ...`), the environments
//! in which Python's own checks must speak first, the clap preamble and the one way output is written (text mode, as Python's `print`: `\n` is `\r\n` on Windows).
//!
//! Environment that hands a call to Python (`MEM_IMPL=python` does so for every command, in `main.rs`):
//!
//! | Variable | Effect | Where |
//! |---|---|---|
//! | `MEM_SANDBOX=1` | the commands that resolve locations pass `sandboxed` to the resolution (no links, parents or children, no registry write) including `hook` and `session-index` (the session start in `mem-core`; `session-start-sync` starts nothing); `memories`, `new`, `synthesis` and `project-synthesis` apply Python's refusal table natively | `sandbox::active`, `defers_for_sandbox`, `sandbox_gate` |
//! | `MEM_TEST_CLOCK=1` with a `MEM_TODAY` that is not a day | exit 2 with Python's line, before any command | `mem::protocol::preflight`, from `main.rs` |
//! | `MEM_REQUIRE_PROTOCOL` that `int()` does not read as a served revision | exit 78 with Python's line, before any command | the same |
//! | a spelling of either that only Python judges exactly | the call is deferred | the same |
//! | no store named at all | the commands that need one print Python's refusal (`store_folder`, `refuse_no_store`), exit 2, with the line about an unmarked default folder when there is one (a folder Python raises on is left to it); a command whose options the sandbox refuses calls `sandbox_gate` first; `history commit --hook` exits 0 silently (not in a sandboxed session, which Python words) | each command, `no_store_exit` |
//!
//! Reading the command line: `show`, `find` and `index` use clap (`parse`), whose inferred long options, `=` forms
//! and help match argparse's for their options; `search` uses clap too, after a hand pre-scan that hands abbreviated
//! options and dash-led values to Python. `confirm`, `remember` and `session-index` parse by hand
//! the exact spellings only (each option written in full, its value in the next word) and hand every other shape to
//! Python: they take values that start with a dash, negative numbers, repeated or abbreviated options, where
//! argparse's abbreviation and prefix rules decide and clap would word or read them differently.

mod canonical;
mod options;
mod unparsed;
mod usage;
mod usage_table;

pub(crate) use canonical::canonical;
pub(crate) use unparsed::unparsed;
pub(crate) use usage::{
    answer as usage_answer, error as usage_error, refusal as usage_refusal,
    refused as usage_refused,
};

use crate::stdin;
use clap::{ArgMatches, Command, error::ErrorKind};
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::{Deferral, Kind, Outcome};
use mem_core::platform::sandbox::{self, Verdict};
use mem_core::platform::text_mode;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::PathBuf;

/// The exit status of a reader that closed the pipe: 128 + SIGPIPE, as `common.broken_pipe_status`.
pub(crate) const BROKEN_PIPE: i32 = 141;

/// `[--root ROOT | --root=ROOT] COMMAND REST...` split into the root and the rest, when COMMAND is one of `names`;
/// `None` for any other shape (an abbreviation of `--root`, a root that looks like an option, another command).
pub(crate) fn split_args<'a>(
    args: &'a [OsString],
    names: &[&str],
) -> Option<(Option<&'a str>, &'a [OsString])> {
    let (root, rest) = match args {
        [flag, value, rest @ ..] if flag == "--root" => {
            let value = value.to_str().filter(|v| !v.starts_with('-'))?;
            (Some(value), rest)
        }
        [joined, rest @ ..] if joined.to_str()?.starts_with("--root=") => {
            (joined.to_str()?.strip_prefix("--root="), rest)
        }
        _ => (None, args),
    };
    let (word, rest) = rest.split_first()?;
    names
        .iter()
        .any(|name| word == name)
        .then_some((root, rest))
}

/// The usage error (exit status 2) for a leading `--root` that [`split_args`] does not take: no value, or one that
/// starts with a dash. `None` for any other command line (`args` are canonical: an abbreviation that is read is
/// already spelled `--root`).
pub(crate) fn refused_root(args: &[OsString]) -> Option<i32> {
    let first = args.first()?.to_str()?;
    if first.len() < 3 || !"--root".starts_with(first) {
        return None;
    }
    let dashed = args
        .get(1)
        .is_none_or(|value| value.to_string_lossy().starts_with('-'));
    dashed.then(|| {
        usage_refusal(&format!(
            "argument {first}: expected a folder, which cannot start with a dash"
        ))
    })
}

/// The most characters of a refused command line that its usage error repeats.
const SHOWN_LINE: usize = 160;

/// `line` cut to [`SHOWN_LINE`] characters, with an ellipsis: it may hold a long body.
fn shortened(line: &str) -> String {
    match line.char_indices().nth(SHOWN_LINE) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}

/// 32 lowercase hexadecimal digits from the system's randomness (`uuid.uuid4().hex`).
pub(crate) fn new_group() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// What a command that may be asked to run says: the exit code it ended with, or why Python must run the call.
pub(crate) type Handled = Result<i32, Deferral>;

/// How a command says "this call is not mine" (another command, or a `--root` shape [`split_args`] does not take):
/// a hand-over with no kind and no reason, so `main::ported` lets the next command try and, when nobody answers,
/// reports `Unported`. Every other hand-over names its kind and reason ([`unported`], [`OrDefer::or_byte_exact`]).
pub(crate) trait OrDefer<T> {
    fn or_not_mine(self) -> Result<T, Deferral>;
    fn or_unported(self, why: &'static str) -> Result<T, Deferral>;
    fn or_byte_exact(self, why: &'static str) -> Result<T, Deferral>;
    /// The hand-over for a command line its parser did not read: `path` is the command, `rest` the words after it
    /// ([`unparsed`] says whether argparse refuses them).
    fn or_unparsed<S: AsRef<OsStr>>(self, path: &[&str], rest: &[S]) -> Result<T, Deferral>;
}

impl<T> OrDefer<T> for Option<T> {
    fn or_not_mine(self) -> Result<T, Deferral> {
        self.ok_or_else(Deferral::bare)
    }

    fn or_unported(self, why: &'static str) -> Result<T, Deferral> {
        self.ok_or_else(|| Deferral::new(Kind::Unported, why))
    }

    fn or_byte_exact(self, why: &'static str) -> Result<T, Deferral> {
        self.ok_or_else(|| Deferral::new(Kind::ByteExact, why))
    }

    fn or_unparsed<S: AsRef<OsStr>>(self, path: &[&str], rest: &[S]) -> Result<T, Deferral> {
        self.ok_or_else(|| unparsed(path, rest))
    }
}

/// Why a command line this command's parser rejects is handed over when [`unparsed`] cannot tell whether argparse
/// refuses it: an option form the port does not read, so the gap is never hidden as byte-only.
pub(crate) const UNPARSED: &str = "an option form this command does not parse";

/// Whether a command's parser takes `word` for an option where it could be a positional.
pub(crate) fn is_option(word: &str) -> bool {
    unparsed::is_option(word)
}

/// "Not this command's call": see [`OrDefer`].
pub(crate) const fn not_mine<T>() -> Result<T, Deferral> {
    Err(Deferral::bare())
}

/// A hand-over because the behavior is not ported.
pub(crate) fn unported<T>(why: &'static str) -> Result<T, Deferral> {
    Err(Deferral::new(Kind::Unported, why))
}

/// A hand-over made only to print Python's exact text.
pub(crate) fn byte_exact<T>(why: &'static str) -> Result<T, Deferral> {
    Err(Deferral::new(Kind::ByteExact, why))
}

/// The working folder, or the hand-over for one this port cannot read.
pub(crate) fn current_dir() -> Result<PathBuf, Deferral> {
    std::env::current_dir()
        .ok()
        .or_unported("a working folder that cannot be read")
}

/// [`config::resolve_store`], with the hand-over for a store path that does not resolve.
pub(crate) fn resolve_store(
    root_arg: Option<&str>,
    env: &Env,
) -> Result<Option<PathBuf>, Deferral> {
    // a `MEM_STORE` that is not UTF-8 is a path for Python and "no value" for `Env`; an empty `--root` names no store
    if root_arg.is_none_or(str::is_empty) && env.is_unreadable("MEM_STORE") {
        return unported(STORE_NOT_TEXT);
    }
    config::resolve_store(root_arg, env)
        .ok()
        .or_unported("a store path that does not resolve")
}

/// Whether a sandboxed session makes Python answer first. Only `projects link`/`unlink` ask it now, and then refuse
/// natively ([`projects_refusal`]).
/// The commands that resolve memory locations (`memories`, `search`, `show`, `curate`, `remember`, `settle`, `project-synthesis`, the handle-based writes, `hook`, `session-index`) do not ask:
/// they pass `sandbox::active` to the location resolution, which drops the link, parents and children. The commands
/// with a file option or a refused option (`memories`, `search`, `show`, `new`, `unify`, `import`, `synthesis`,
/// `synthesis integrate`, `project-synthesis`) ask [`sandbox_gate`] for Python's refusal table first.
pub(crate) fn defers_for_sandbox(env: &Env) -> bool {
    sandbox::active(env)
}

/// The sandbox's refusal table, which Python runs once the command line is parsed (`mem.py` `_dispatch`): `Ok` when
/// the call goes on, `Err(Some(code))` when the refusal is printed (`mem: <reason>`, exit 2), `Err(None)` when
/// Python must answer. `options` are the parsed options that can matter, as `sandbox::refusal` takes them.
pub(crate) fn sandbox_gate(
    env: &Env,
    command: &str,
    options: &[(&str, &str)],
) -> Result<(), Handled> {
    if !sandbox::active(env) {
        return Ok(());
    }
    let cwd = current_dir().map_err(Err)?;
    match sandbox::refusal(command, options, env, &cwd) {
        Verdict::Allowed => Ok(()),
        Verdict::Refused(reason) => Err(Ok(refuse(&reason))),
        Verdict::Defer => Err(unported("a sandbox refusal this port does not decide")),
    }
}

/// `mem projects link` and `unlink` in a sandboxed session (`_store_for_projects`, after `cmd_projects` found a data
/// folder): the refusal printed and its exit status; `None` when the session is not sandboxed or Python must say why
/// there is no data folder.
pub(crate) fn projects_refusal(env: &Env) -> Handled {
    if sandbox::active(env) && config::data_dir(env).is_some() {
        Ok(refuse(sandbox::PROJECTS_REFUSAL))
    } else {
        unported("a sandboxed projects call without a data folder")
    }
}

/// `common.NO_STORE`: what Python says when no rung of the store precedence names a store.
const NO_STORE: &str = "mem: no store is set. Run \"mem init\" to create the default store, or set the plugin's \"store\" option, or pass --root <folder>, or set MEM_STORE.";

/// The store folder a command that needs one opens (`mem.py` `_dispatch_store`), or what the command returns instead:
/// `Some(2)` after the refusal for a call that names no store is printed, `None` when Python must answer (a store
/// that is no folder, a default folder without its marker, a sandboxed session, a `~user` path).
pub(crate) fn store_folder(root_arg: Option<&str>, env: &Env) -> Result<PathBuf, Handled> {
    match resolve_store(root_arg, env).map_err(Err)? {
        Some(root) if root.is_dir() => Ok(root),
        Some(_) => Err(unported("a store path that is no folder")),
        None => Err(refuse_no_store(env)),
    }
}

/// [`store_folder`] for a command that `_store_refusal` refuses on a store path that is no folder (every command that
/// needs the store; `show` does not use it: Python shows memory handles without a store folder).
pub(crate) fn store_folder_refusing(root_arg: Option<&str>, env: &Env) -> Result<PathBuf, Handled> {
    match resolve_store(root_arg, env).map_err(Err)? {
        Some(root) if root.is_dir() => Ok(root),
        Some(root) => Err(refuse_store_path(&root)),
        None => Err(refuse_no_store(env)),
    }
}

/// [`store_folder_refusing`] for a command that writes to the store (`_store_refusal`): a store folder without its
/// marker is refused in Python's words, naming `command` (the top-level word) and exit 2. `None` (Python answers)
/// when the marker's `stat` raises there.
pub(crate) fn writable_store_folder(
    root_arg: Option<&str>,
    env: &Env,
    command: &str,
) -> Result<PathBuf, Handled> {
    let root = store_folder_refusing(root_arg, env)?;
    let marker = root.join(config::STORE_MARKER);
    if files::stat_raises(&marker) {
        return Err(unported("a store marker Python cannot stat"));
    }
    if !files::is_file(&marker) {
        return Err(Ok(refuse(&format!(
            "{command} writes to the store, which is read-only: it has no mem-store.yaml (create a store with \"mem init\")."
        ))));
    }
    // `rename`, `unify` and `note` look for themselves, with their own exit status
    if !matches!(command, "rename" | "unify" | "note") {
        listed_note_folders(&root)?;
    }
    Ok(root)
}

/// The refusal, before the first write, of a store with a note folder that cannot be listed: a note the command does
/// not see is one it would not keep in step.
pub(crate) fn listed_note_folders(root: &std::path::Path) -> Result<(), Handled> {
    match mem_core::notes::unlisted_folder(root) {
        Some(problem) => Err(Ok(refuse(&problem))),
        None => Ok(()),
    }
}

/// `_store_refusal` for a store path that is no folder: the line Python prints and the exit status 2; `None` when
/// Python must answer (a `stat` it raises on, a path that is not text).
pub(crate) fn refuse_store_path(root: &std::path::Path) -> Handled {
    let Some(text) = files::path_text(root) else {
        return unported("a store path Python cannot print");
    };
    // pathlib stats the normalized text: `file/` is the file there, while the raw path raises `ENOTDIR`
    let stated = std::path::Path::new(&text);
    if files::stat_raises(stated) {
        return unported("a store path Python cannot stat");
    }
    let what = if std::fs::metadata(stated).is_ok() {
        "the store is not a folder"
    } else {
        "the store folder does not exist"
    };
    Ok(refuse(&format!("{what}: {text}")))
}

/// The refusal of a call that names no store (`common.no_store_message`): Python's line on stderr, then the one about
/// an unmarked default folder, and the exit status 2. A sandboxed session is refused by `sandbox_gate` before the
/// store is looked up, so a command whose options the sandbox refuses calls the gate first. `None` when Python must
/// answer (a default folder it raises on, a path that is not text).
pub(crate) fn refuse_no_store(env: &Env) -> Handled {
    let unmarked = match unmarked_default_folder(env) {
        Unmarked::No => {
            text_mode::write_stderr(&format!("{NO_STORE}\n"));
            return Ok(2);
        }
        Unmarked::Raises => None,
        Unmarked::Folder(folder) => Some(folder),
    };
    let Some(text) = unmarked.as_deref().and_then(files::path_text) else {
        return unported("an unmarked default store folder Python raises on or cannot print");
    };
    text_mode::write_stderr(&format!(
        "{NO_STORE}\nmem: {text} has no {}, so it is not used; add the file by hand only if you own that folder and mean to write to it.\n",
        config::STORE_MARKER
    ));
    Ok(2)
}

/// [`refuse_no_store`], or for a `silent` caller (the session hook of `history`) exit 0 without a word.
pub(crate) fn no_store_exit(env: &Env, silent: bool) -> Handled {
    if !silent {
        return refuse_no_store(env);
    }
    if sandbox::active(env) {
        return unported("a sandboxed session's silent hook");
    }
    Ok(0)
}

/// What `no_store_message` finds at the default store folder.
enum Unmarked {
    /// Nothing to name: no folder, or one with its marker.
    No,
    /// A folder Python raises on, which it words.
    Raises,
    /// An existing folder without its marker.
    Folder(PathBuf),
}

fn unmarked_default_folder(env: &Env) -> Unmarked {
    let Some(folder) = config::default_store_path_for(cfg!(windows), env) else {
        return Unmarked::No;
    };
    if files::stat_raises(&folder) {
        return Unmarked::Raises;
    }
    if files::is_dir(&folder) && !files::is_file(&folder.join(config::STORE_MARKER)) {
        Unmarked::Folder(folder)
    } else {
        Unmarked::No
    }
}

/// Prints `mem: <reason>` on stderr as `print(..., file=sys.stderr)` does and returns the exit status 2.
pub(crate) fn refuse(reason: &str) -> i32 {
    text_mode::write_stderr(&format!("mem: {reason}\n"));
    2
}

/// The variables a command reads to find its files and settings.
const NEEDED: [&str; 15] = [
    "HOME",
    "USERPROFILE",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "MEM_DATA",
    "MEM_PROJECT",
    "MEM_HOST",
    "MEM_SANDBOX",
    "MEM_SANDBOX_ROOTS",
    "MEM_USAGE_LOG",
    "MEM_PLUGIN_ROOT",
];

/// The refusal of a variable the command needs (`NEEDED` or `more`) whose value is not text: printed, exit status 2.
/// Any other variable that is not text is ignored.
pub(crate) fn refuse_unreadable(env: &Env, more: &[&str]) -> Option<i32> {
    NEEDED
        .iter()
        .chain(more)
        .find(|name| env.is_unreadable(name))
        .map(|name| {
            refuse(&format!(
                "the environment variable {name} is not UTF-8 text."
            ))
        })
}

const STORE_NOT_TEXT: &str = "a store path that is not text";

/// The refusal of a call that a command gave up on because of what it was given: a `MEM_STORE` or a body on standard
/// input that is not UTF-8. Nothing was written: both are read before the first write.
pub(crate) fn refused_input(why: &Deferral, env: &Env) -> Option<i32> {
    if why.why == STORE_NOT_TEXT && env.is_unreadable("MEM_STORE") {
        return Some(refuse(
            "the environment variable MEM_STORE is not UTF-8 text.",
        ));
    }
    stdin::refused_body().then(|| refuse("standard input is not UTF-8 text."))
}

/// The usage error (exit status 2) for a line argparse would take in a form this binary does not: it names the form,
/// the words and the command's usage. `None` for a hand-over that is not about the command line.
pub(crate) fn refused_form(why: &Deferral, args: &[OsString]) -> Option<i32> {
    if !unparsed::is_form(&why.why) {
        return None;
    }
    let words: Vec<String> = args
        .iter()
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let path = match words.as_slice() {
        [root, _, command, ..] if root == "--root" => command.as_str(),
        [first, command, ..] if first.starts_with("--root=") => command.as_str(),
        [command, ..] => command.as_str(),
        [] => "",
    };
    let message = format!(
        "this command line cannot be read ({}): {}",
        why.why,
        shortened(&words.join(" "))
    );
    usage_error(path, &message).or_else(|| Some(usage_refusal(&message)))
}

/// What the clap preamble of a command decided.
pub(crate) enum Parsed {
    /// `--help`: the text clap prints (`print_help`), the exit status 0.
    Help(clap::Error),
    Matches(ArgMatches),
    /// A parse error: argparse words it and exits with it, so Python runs the call.
    Defer,
}

/// The words after the command as text; `None` when one is not UTF-8 (argparse reads it as bytes) or is a bare `--`
/// (clap reads it as the end of the options, argparse refuses it as an unrecognized argument).
pub(crate) fn plain_words(rest: &[OsString]) -> Option<Vec<&str>> {
    rest.iter()
        .map(|word| word.to_str().filter(|text| *text != "--"))
        .collect()
}

/// Parses `words` (after the command) with `command`, whose `bin_name` heads the argv clap sees.
pub(crate) fn parse(command: Command, words: &[&str]) -> Parsed {
    let bin = command.get_bin_name().unwrap_or_default().to_owned();
    // a value or a positional may start with a dash: `usage::refused` has refused the lines where that is an option.
    // A positional would swallow the flags after it, so it takes such words only on a line without an option
    let flagged = words.iter().any(|word| is_option(word));
    let command = command.mut_args(|arg| {
        if arg.get_action().takes_values() && !(arg.is_positional() && flagged) {
            arg.allow_hyphen_values(true)
        } else {
            arg
        }
    });
    match command.try_get_matches_from(std::iter::once(bin.as_str()).chain(words.iter().copied())) {
        Ok(matches) => Parsed::Matches(matches),
        Err(error) if error.kind() == ErrorKind::DisplayHelp => Parsed::Help(error),
        Err(_) => Parsed::Defer,
    }
}

/// What `plan` of a clap command settled when it did not hand the call to Python.
pub(crate) enum Step<T> {
    /// Print the help and exit 0.
    Help(clap::Error),
    Run(T),
}

/// What the words of a command without arguments ask for: its help or its one answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Bare {
    Help,
    Print,
}

/// `None` for every shape argparse words itself.
pub(crate) fn bare(words: &[&str]) -> Option<Bare> {
    match words {
        [] => Some(Bare::Print),
        ["-h" | "--help"] => Some(Bare::Help),
        _ => None,
    }
}

/// Prints the help of `command` (its `bin_name` heads the usage) and returns the exit status.
pub(crate) fn help(command: Command) -> i32 {
    let bin = command.get_bin_name().unwrap_or_default().to_owned();
    let help = command.try_get_matches_from([bin.as_str(), "--help"]);
    help.err().map_or(0, |error| print_help(&error))
}

/// Prints the help clap made and returns the exit status.
pub(crate) fn print_help(error: &clap::Error) -> i32 {
    // argparse prints help with `print`: a text-mode stream
    let mut out = std::io::stdout().lock();
    let text = error.render().to_string();
    let _ = out
        .write_all(&text_mode::native(text.as_bytes()))
        .and_then(|()| out.flush());
    0
}

/// Writes `stdout` whole and flushes, then `stderr` (a closed stderr changes nothing); `Err` holds the exit status of
/// a reader that closed standard output, as `common.broken_pipe_status`.
pub(crate) fn emit(stdout: &[u8], stderr: &[u8]) -> Result<(), i32> {
    let mut out = std::io::stdout().lock();
    if out
        .write_all(&text_mode::native(stdout))
        .and_then(|()| out.flush())
        .is_err()
    {
        return Err(BROKEN_PIPE);
    }
    let _ = std::io::stderr()
        .lock()
        .write_all(&text_mode::native(stderr));
    Ok(())
}

/// Prints `stdout` then `stderr` through `emit` and returns `code`, or the broken-pipe status when `emit` failed.
pub(crate) fn finish(stdout: &[u8], stderr: &[u8], code: i32) -> i32 {
    emit(stdout, stderr).err().unwrap_or(code)
}

/// Prints what the engine answered and returns its exit code, or the deferral with its reason.
pub(crate) fn answer(outcome: Outcome) -> Handled {
    // a body on standard input that is not UTF-8 is a refused input, whatever the command made of it
    if stdin::refused_body() {
        return Ok(refuse("standard input is not UTF-8 text."));
    }
    match outcome {
        Outcome::Defer(why) => Err(why),
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Ok(finish(stdout.as_bytes(), stderr.as_bytes(), code)),
    }
}

/// Test helper shared by every unit test that builds an argv.
#[cfg(test)]
pub(crate) fn argv(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[cfg(test)]
mod tests {
    use super::{Bare, argv, bare, defers_for_sandbox, plain_words, split_args};
    use mem_core::config::Env;

    #[test]
    fn a_bare_command_takes_only_the_exact_words() {
        assert_eq!(bare(&[]), Some(Bare::Print));
        assert_eq!(bare(&["-h"]), Some(Bare::Help));
        assert_eq!(bare(&["--help"]), Some(Bare::Help));
        for words in [vec!["--he"], vec!["x"], vec!["--"], vec!["-h", "-h"]] {
            assert_eq!(bare(&words), None, "{words:?}");
        }
    }

    #[test]
    fn a_command_is_taken_only_after_no_root_or_an_exact_one() {
        type Split<'a> = Option<(Option<&'a str>, &'a [&'a str])>;
        let cases: [(&[&str], Split); 11] = [
            (&["cmd", "a"], Some((None, &["a"]))),
            (&["cmd"], Some((None, &[]))),
            (&["--root", "/s", "cmd", "a"], Some((Some("/s"), &["a"]))),
            (&["--root=/s", "cmd", "a"], Some((Some("/s"), &["a"]))),
            (&["other", "a"], None),
            (&["--ro", "/s", "cmd"], None),
            (&["--root", "-x", "cmd", "a"], None),
            (&["--root", "/s"], None),
            (&["--root=/s"], None),
            (&["-h"], None),
            (&[], None),
        ];
        for (words, expected) in cases {
            let args = argv(words);
            let got = split_args(&args, &["cmd", "alias"])
                .map(|(root, rest)| (root, rest.iter().map(|w| w.to_str().unwrap()).collect()));
            let expected = expected.map(|(root, rest)| (root, rest.to_vec()));
            assert_eq!(got, expected, "{words:?}");
        }
        assert!(split_args(&argv(&["alias"]), &["cmd", "alias"]).is_some());
    }

    #[test]
    fn only_a_sandboxed_session_hands_a_call_to_python() {
        let defers =
            |pairs: &[(&str, &str)]| defers_for_sandbox(&Env::from_pairs(pairs.iter().copied()));
        assert!(!defers(&[]));
        assert!(defers(&[("MEM_SANDBOX", "1")]));
        assert!(!defers(&[("MEM_SANDBOX", "0")]));
        assert!(!defers(&[("MEM_TODAY", "tomorrow")]));
        assert!(!defers(&[("MEM_REQUIRE_PROTOCOL", "2")]));
    }

    #[test]
    fn words_are_text_and_never_a_bare_double_dash() {
        assert_eq!(plain_words(&argv(&["a", "--b"])), Some(vec!["a", "--b"]));
        assert_eq!(plain_words(&argv(&["a", "--"])), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_store_that_is_not_text_is_left_to_python_unless_a_root_names_one() {
        use super::resolve_store;
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let env = Env::from_vars(
            false,
            [(
                OsString::from("MEM_STORE"),
                OsString::from_vec(b"/x/\xff".to_vec()),
            )],
        );
        // an empty `--root` names nothing, so the variable still counts (as in `store_source_for`)
        assert!(resolve_store(None, &env).is_err());
        assert!(resolve_store(Some(""), &env).is_err());
        assert!(resolve_store(Some("/s"), &env).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_word_that_is_not_text_is_refused() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(plain_words(&[OsString::from_vec(vec![0xff])]), None);
    }
}
