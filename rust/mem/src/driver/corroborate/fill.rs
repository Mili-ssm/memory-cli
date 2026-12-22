//! `mem-corroborate fill` (`corroborate/fill.py`, `cli.py::cmd_fill`): the short form and topic of the lessons that
//! lack them. `fill --dry-run --out FILE` asks one session and writes its proposals for the owner; `fill --items
//! FILE` applies that file; [`auto::fill_auto`] does both with a second session in the owner's place.

pub mod apply;
pub mod auto;
mod dry_run;

use super::ask::{interrupted, read_value};
use super::journal::write_private;
use crate::driver::env::{self, child_env};
use crate::driver::{Step, jobs};
use mem_core::config::{self, Env};
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use mem_core::usage;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

const NAME: &str = "mem-corroborate";
/// `DEFAULT_BUDGET`: USD per session.
const DEFAULT_BUDGET: f64 = 0.25;
const USAGE: &str = "usage: mem-corroborate fill --dry-run --out FILE [--claude PATH] [--budget USD] | fill --items FILE";

/// The argv of `fill`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    pub claude: Option<String>,
    pub runner: Option<String>,
    pub budget: Option<String>,
    pub dry_run: bool,
    pub out: Option<OsString>,
    pub items: Option<OsString>,
}

/// The `fill` subcommand.
pub(super) fn subcommand() -> clap::Command {
    let value = |name: &'static str| {
        clap::Arg::new(name)
            .long(name)
            .value_parser(clap::value_parser!(OsString))
            .allow_hyphen_values(true)
    };
    clap::Command::new("fill")
        .about(
            "propose the short form and topic of lessons for the owner to read, or apply that file",
        )
        .infer_long_args(true)
        .args_override_self(true)
        .arg(value("claude").value_parser(clap::value_parser!(String)))
        .arg(value("runner").value_parser(["claude", "codex"]))
        .arg(value("budget").value_parser(clap::value_parser!(String)))
        .arg(
            clap::Arg::new("dry-run")
                .long("dry-run")
                .action(clap::ArgAction::SetTrue),
        )
        .arg(value("out"))
        .arg(value("items"))
}

pub(super) fn args_of(found: &clap::ArgMatches) -> Args {
    let text = |name: &str| found.get_one::<String>(name).cloned();
    let path = |name: &str| {
        found
            .get_one::<OsString>(name)
            .filter(|value| !value.is_empty())
            .cloned()
    };
    Args {
        claude: text("claude"),
        runner: text("runner"),
        budget: text("budget"),
        dry_run: found.get_flag("dry-run"),
        out: path("out"),
        items: path("items"),
    }
}

pub(super) fn say(line: &str) {
    mem_core::platform::text_mode::write_stdout(&format!("{line}\n"));
}

/// `mem-corroborate: <why>` on stderr and `code`.
pub(super) fn complain(code: i32, why: &str) -> i32 {
    mem_core::platform::text_mode::write_stderr(&format!("{NAME}: {why}\n"));
    code
}

/// The exit code of a run that ended in `error`: the signal's for an interrupt.
pub(super) fn stopped(what: &str, error: &PyError) -> i32 {
    match interrupt::requested() {
        Some(signal) => 128 + signal,
        None => complain(1, &format!("{what}: {}", error.text())),
    }
}

/// `budget_of`: a finite number above 0, else the default.
pub(super) fn budget_of(value: Option<&str>) -> f64 {
    value
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

/// `--claude`, else `CLAUDE_CODE_EXECPATH`, else the `claude` on the `PATH`; `None` when it is empty or not found.
pub(super) fn claude_of(flag: Option<&str>, env: &Env) -> Option<String> {
    flag.map(str::to_owned)
        .or_else(|| {
            env.get("CLAUDE_CODE_EXECPATH")
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            mem_core::platform::executables::resolve(
                "claude",
                Some(env.get_exact("PATH").unwrap_or("")),
                true,
            )
        })
        .filter(|claude| !claude.is_empty())
}

/// What every form of `fill` runs on: this process's environment, the one the settings are read from, and the state
/// folder of the pass.
#[derive(Debug)]
pub struct Host<'a> {
    pub env: &'a Env,
    pub process: &'a HashMap<String, String>,
    pub cdir: &'a Path,
}

impl Host<'_> {
    pub(super) fn sandboxed(&self) -> bool {
        self.env.get("MEM_SANDBOX") == Some("1")
    }
}

/// The `mem` of this installation and the environment of its calls.
#[derive(Debug)]
pub struct Tool {
    pub mem: PathBuf,
    pub env: HashMap<String, String>,
}

impl Tool {
    /// `None` when there is no `mem` beside this binary, or its installation cannot be read.
    #[must_use]
    pub fn of(host: &Host<'_>) -> Option<Self> {
        let package = env::package_of(host.env)?;
        Some(Self {
            mem: env::sibling_mem()?,
            env: child_env(host.process.clone(), package.parent()),
        })
    }
}

/// `mem-corroborate fill`.
pub(super) fn command(args: &Args, env: &Env, cdir: &Path) -> i32 {
    if args.items.is_some() {
        if args.dry_run || args.out.is_some() {
            return complain(
                2,
                &format!(
                    "--items applies a file and goes with neither --dry-run nor --out\n{USAGE}"
                ),
            );
        }
    } else if !args.dry_run || args.out.is_none() {
        return complain(
            2,
            &format!(
                "fill writes nothing unread: it needs --dry-run --out FILE or --items FILE\n{USAGE}"
            ),
        );
    }
    let Some(mut process) = env::process_vars() else {
        return complain(2, "an environment variable is not text");
    };
    // `pin_flag`: the flag outranks every other source for the rest of the run
    if let Some(runner) = &args.runner {
        process.insert("MEM_RUNNER".to_owned(), runner.clone());
    }
    let host = Host {
        env,
        process: &process,
        cdir,
    };
    interrupt::install();
    match (&args.items, &args.out) {
        (Some(items), _) => apply_file(&host, items),
        (None, Some(out)) => dry_run::run(&host, args, out),
        (None, None) => 2,
    }
}

/// `resolve_runner` for the other passes.
pub(super) fn runner_for(host: &Host<'_>) -> Result<mem_core::runner::Runner, PyError> {
    dry_run::runner_of(host)
}

/// `Path(raw).expanduser()`; a path this build cannot expand is kept as written.
pub(super) fn expanded(raw: &OsString, env: &Env) -> PathBuf {
    raw.to_str()
        .and_then(|text| config::expand_user(text, env).ok())
        .unwrap_or_else(|| PathBuf::from(raw))
}

/// `fill --items FILE`.
fn apply_file(host: &Host<'_>, items: &OsString) -> i32 {
    let path = expanded(items, host.env);
    let Some(PyValue::List(items)) = read_value(&path) else {
        return complain(
            2,
            &format!("{} is not a JSON list of items", path.display()),
        );
    };
    let lock = match jobs::take_lock(host.cdir) {
        Ok(Some(lock)) => lock,
        Ok(None) => return complain(1, "a run is going: try again later"),
        Err(error) => return stopped("fill failed", &error),
    };
    let Some(tool) = Tool::of(host) else {
        return complain(1, "fill failed: this installation has no usable `mem`");
    };
    let code =
        apply_locked(host, &tool, &items).unwrap_or_else(|error| stopped("fill failed", &error));
    drop(lock);
    code
}

/// `HH:MM:SS` stamps and `<stamp>-<pid>` of a run folder that does not exist yet.
fn fill_run_folder(cdir: &Path) -> Step<PathBuf> {
    let base = format!("{}-{}", jobs::clock("%Y%m%d-%H%M%S")?, std::process::id());
    let runs = cdir.join("runs");
    let mut run = runs.join(format!("{base}-fill"));
    let mut n = 1;
    while run.exists() {
        n += 1;
        run = runs.join(format!("{base}-{n}-fill"));
    }
    Ok(run)
}

fn count(n: usize) -> PyValue {
    PyValue::Int(i128::try_from(n).unwrap_or(i128::MAX))
}

fn apply_locked(host: &Host<'_>, tool: &Tool, items: &[PyValue]) -> Step<i32> {
    let start = Instant::now();
    let run = fill_run_folder(host.cdir)?;
    let done = apply::apply_fill(host, tool, items, &run, true)?;
    interrupted()?;
    let counts = [
        ("asked", items.len()),
        ("written", done.written),
        ("dropped", done.dropped),
        ("failed", done.failed),
    ]
    .map(|(name, n)| (name.to_owned(), count(n)));
    let now = usage::utc_now().replace('Z', "+00:00");
    let line = [
        ("t".to_owned(), PyValue::Str(now)),
        ("fill".to_owned(), PyValue::Dict(counts.into())),
        (
            "ms".to_owned(),
            PyValue::Int(i128::try_from(start.elapsed().as_millis()).unwrap_or(i128::MAX)),
        ),
    ];
    append_json_line(host.cdir, &PyValue::dumps_pairs(&line, Mode::Utf8))
        .map_err(crate::driver::os(host.cdir))?;
    let name = run.file_name().unwrap_or_default().to_string_lossy();
    say(&format!(
        "{NAME}: fill: {} asked, {} written, {} dropped, {} failed; undo with: {NAME} undo {name}",
        items.len(),
        done.written,
        done.dropped,
        done.failed
    ));
    Ok(i32::from(done.failed > 0))
}

/// `jobs.append_log`: one line of `log.jsonl` in the state folder.
fn append_json_line(cdir: &Path, line: &str) -> io::Result<()> {
    mem_core::platform::files::private_dir(cdir)?;
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(cdir.join("log.jsonl"))?
        .write_all(format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{budget_of, subcommand};

    #[test]
    fn a_budget_that_is_no_positive_number_is_the_default() {
        for (given, held) in [
            (None, 0.25),
            (Some(" 0.5 "), 0.5),
            (Some("0"), 0.25),
            (Some("-1"), 0.25),
            (Some("nan"), 0.25),
            (Some("x"), 0.25),
        ] {
            assert!((budget_of(given) - held).abs() < 1e-9, "{given:?}");
        }
    }

    #[test]
    fn the_last_of_a_repeated_option_holds_and_a_runner_is_one_of_two() {
        let read = |args: &[&str]| subcommand().try_get_matches_from(args);
        let found = read(&["fill", "--budget", "-1", "--dry", "--out", "a", "--out=b"]);
        let args = super::args_of(&found.expect("read"));
        assert_eq!(args.out, Some("b".into()));
        assert!(args.dry_run);
        assert!(read(&["fill", "--runner", "other"]).is_err());
    }
}
