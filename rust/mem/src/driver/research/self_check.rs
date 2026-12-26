//! `mem-research --self-check` (`research/pipeline.py::self_check`): no model, no network. In a temporary folder it
//! proves, on this driver's own code, the limits and the budget rule, the web session's command and environment, the
//! tool lists of the file sessions, the reply and passage helpers, the refusal of an uncovered finding and the
//! question gate. The environment is built here and passed on, never set in the process; no signal handler is
//! installed.

use super::memory::file_cmd;
use super::run::Context;
use super::{limits, web};
use crate::driver::env::{self, check_env};
use crate::driver::start;
use mem_core::config::Env;
use mem_core::platform::text_mode;
use mem_core::research::{
    WebReply, finding_problem, load_terms, parse_web_reply, question_problem, select_passages,
};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

/// The first check that failed.
type Check = Result<(), &'static str>;

fn holds(ok: bool, what: &'static str) -> Check {
    ok.then_some(()).ok_or(what)
}

/// The values after `flag` in `cmd`, `count` of them.
fn after<'a>(cmd: &'a [String], flag: &str, count: usize) -> &'a [String] {
    cmd.iter()
        .position(|each| each == flag)
        .map_or(&[][..], |at| {
            let rest = &cmd[at + 1..];
            &rest[..count.min(rest.len())]
        })
}

/// `LIMITS` of the three depths and the budget rule: a bad or non-positive `--budget` is the depth's own.
fn limits_hold() -> Check {
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    holds(
        close(start::setting_budget(Some("x"), limits("deep").budget), 2.0)
            && close(
                start::setting_budget(Some("0.3"), limits("deep").budget),
                0.3,
            )
            && close(
                start::setting_budget(Some("-1"), limits("contrast").budget),
                0.5,
            )
            && close(start::setting_budget(None, limits("memory").budget), 0.25),
        "the budget of a run",
    )?;
    holds(
        [("memory", 0), ("contrast", 5), ("deep", 15)]
            .iter()
            .all(|(depth, pages)| limits(depth).pages == *pages)
            && limits("contrast").seconds < 600.0
            && limits("deep").seconds < 600.0,
        "the pages and the time of each depth",
    )
}

/// The environment of a session carries no `MEM_*` or plugin variable and no `mem` on its `PATH`; the commands of the
/// web session and of the file sessions have only the tools they need.
fn sessions_hold(vars: &HashMap<String, String>, tmp: &Path) -> Check {
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).map_err(|_| "the temporary folder")?;
    fs::write(
        bin.join(if cfg!(windows) { "mem.exe" } else { "mem" }),
        "#!/bin/sh\n",
    )
    .map_err(|_| "the temporary folder")?;
    let separator = if cfg!(windows) { ";" } else { ":" };
    let mut given = vars.clone();
    for name in [
        "MEM_STORE",
        "CLAUDE_PLUGIN_ROOT",
        "CLAUDE_PLUGIN_OPTION_STORE",
    ] {
        given.insert(name.to_owned(), "x".to_owned());
    }
    let path = format!(
        "{}{separator}{}",
        bin.display(),
        given.get("PATH").map_or("", String::as_str)
    );
    given.insert("PATH".to_owned(), path);
    let vars = mem_core::runner::session_env(&given);
    holds(
        !vars
            .keys()
            .any(|name| name.starts_with("MEM_") || name.starts_with("CLAUDE_PLUGIN")),
        "a MEM or plugin variable reached a session",
    )?;
    holds(
        !vars.get("PATH").is_some_and(|path| {
            path.split(separator)
                .any(|folder| has_mem(Path::new(folder)))
        }),
        "mem is on a session's PATH",
    )?;
    let settings = tmp.join("s.json");
    let cmd = web::command("claude", "prompt", &settings, 0.2);
    holds(
        after(&cmd, "--tools", 1) == ["WebSearch,WebFetch"]
            && cmd.iter().any(|each| each == "--strict-mcp-config")
            && !cmd.iter().any(|each| each == "--plugin-dir")
            && after(&cmd, "--allowedTools", 2) == ["WebSearch", "WebFetch"],
        "the web session's command",
    )?;
    let ctx = Context {
        claude: "claude".to_owned(),
        store: tmp.join("store"),
        session_env: HashMap::new(),
        child_env: HashMap::new(),
        mem: tmp.join("mem"),
        settings,
    };
    let cmd = file_cmd(&ctx, "prompt", &tmp.join("w"), 0.2);
    holds(
        after(&cmd, "--tools", 1) == ["Read,Write,Edit"]
            && cmd.iter().any(|each| each == "--strict-mcp-config")
            && !cmd.iter().any(|each| each == "Bash"),
        "the tools of a file session",
    )?;
    holds(
        after(&cmd, "--allowedTools", 3).iter().all(|rule| {
            ["Read(", "Write(", "Edit("]
                .iter()
                .any(|start| rule.starts_with(start))
        }),
        "the permission rules of a file session",
    )
}

fn has_mem(folder: &Path) -> bool {
    mem_core::platform::executables::find_in(folder, "mem", true).is_some()
}

/// The reply and passage helpers, the refusal of a finding its quote does not cover, and the question gate.
fn helpers_hold(env: &Env) -> Check {
    holds(
        matches!(
            parse_web_reply("```json\n[{\"item\": \"q\"}]\n```"),
            WebReply::Rows(rows) if rows.len() == 1
        ) && matches!(
            parse_web_reply("no"),
            WebReply::Unreadable(_) | WebReply::NoRows
        ),
        "the web reply helper",
    )?;
    let passages = select_passages(
        "Alpha beta gamma are named here.\n\nUnrelated words only here.",
        "alpha beta",
        1000,
    );
    holds(
        passages
            .first()
            .is_some_and(|first| first.starts_with("Alpha")),
        "the passage helper",
    )?;
    holds(
        finding_problem("It holds 5000 cycles", "It holds 4000 cycles in the lab").is_some(),
        "the refusal of a finding its quote does not cover",
    )?;
    holds(
        question_problem("What is the limit?", &load_terms(env)).is_ok(),
        "the question gate lets a plain question through",
    )?;
    holds(
        question_problem("", &load_terms(env)).is_err(),
        "the question gate refuses an empty question",
    )
}

/// The exit code once every check ran in a temporary folder, or `None` for what Python must answer (an installation
/// this port cannot read, no folder to work in): nothing is left behind then. `vars` is the process environment.
pub(super) fn answer(env: &Env, vars: HashMap<String, String>) -> Option<i32> {
    env::package_of(env)?;
    let tmp = tempfile::Builder::new()
        .prefix("mem-research-check-")
        .tempdir()
        .ok()?;
    let vars = check_env(vars, tmp.path());
    let env = Env::from_vars(
        cfg!(windows),
        vars.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
    );
    let outcome = limits_hold()
        .and_then(|()| sessions_hold(&vars, tmp.path()))
        .and_then(|()| helpers_hold(&env));
    Some(match outcome {
        Ok(()) => {
            text_mode::write_stdout("self-check passed\n");
            0
        }
        Err(failed) => {
            text_mode::write_stderr(&format!("mem-research: self-check failed: {failed}\n"));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{helpers_hold, limits_hold};
    use mem_core::config::Env;

    #[test]
    fn the_limits_and_the_helpers_of_python_hold() {
        assert_eq!(limits_hold(), Ok(()));
        assert_eq!(
            helpers_hold(&Env::from_pairs([("HOME", "/nonexistent-home")])),
            Ok(())
        );
    }
}
