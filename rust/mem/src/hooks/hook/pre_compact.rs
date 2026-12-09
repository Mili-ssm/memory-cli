//! `mem hook pre-compact` on the Claude host: the port of `hooks/pre_compact.py`. It prints the handoff instruction for
//! the summary, then, with the option `auto_capture` exactly `true`, starts `mem-capture auto --trigger pre-compact
//! [--claude PATH]` detached with the hook's input on its standard input (trailing newlines dropped, one added, as the
//! bash fed it). The input need not be JSON. The Codex host reads its options from config files: Python's.
//!
//! A capture wanted where the interpreter of the installation cannot be learned goes to Python before standard
//! input is read (`needs_python`).

use super::detached;
use super::input;
use mem::installation;
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;

const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
/// `handoff.INSTRUCTION`.
const INSTRUCTION: &str = "End the summary with this block, one line per field, so the next context resumes from it:
HANDOFF
task: <the task in progress, in one sentence>
state: <what is done>
next: <the next step>
verified: <what a check or the owner confirmed>
unverified: <what is claimed but not checked>
plan: <path of the active plan file, or \"no plan\">
Before the block, list every decision, constraint, pitfall or finding of this session that was not yet recorded with mem remember, one per line, each line starting with \"not yet recorded:\", so that the next context can record them.";

fn captures(env: &Env) -> bool {
    env.get_exact(AUTO_CAPTURE) == Some("true")
}

/// Whether the capture the hook must start cannot be started by this port.
pub(super) fn needs_python(env: &Env) -> bool {
    captures(env) && installation::install(env).is_none()
}

/// The text the hook prints; it reads standard input and starts the capture first when one is wanted.
pub(super) fn output(env: &Env) -> Vec<u8> {
    if captures(env) {
        let raw = input::decode(&input::read_stdin(input::DEADLINE));
        if let Some(install) = installation::install(env) {
            let claude = find_claude(env.vars());
            let mut args = vec!["auto", "--trigger", "pre-compact"];
            if !claude.is_empty() {
                args.extend(["--claude", &claude]);
            }
            let text = format!("{}\n", raw.trim_end_matches('\n'));
            let runner = env.get_exact(RUNNER).unwrap_or_default();
            detached::start(
                env,
                &install,
                Some("mem-capture"),
                &args,
                Some(&text),
                &[("MEM_RUNNER_OPTION", runner)],
            );
        }
    } else {
        input::drain_stdin(input::DEADLINE);
    }
    format!("{INSTRUCTION}\n").into_bytes()
}
