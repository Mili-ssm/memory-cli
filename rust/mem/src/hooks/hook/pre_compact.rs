//! `mem hook pre-compact`: the port of `hooks/pre_compact.py`. It prints the handoff instruction for the summary
//! (nothing on Codex, which ignores this hook's output), then, with the option `auto_capture` exactly `true`, starts `mem-capture auto --trigger pre-compact
//! [--claude PATH]` detached with the hook's input on its standard input (trailing newlines dropped, one added, as the
//! bash fed it). The input need not be JSON.
//!
//! A capture wanted with neither a `mem-capture` binary nor a known interpreter goes to Python before standard input
//! is read (`needs_python`).

use super::detached;
use super::input;
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;
use mem_core::session::handoff::INSTRUCTION;

const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
const ENTRY: &str = "mem-capture";

fn captures(env: &Env) -> bool {
    env.get_exact(AUTO_CAPTURE) == Some("true")
}

/// Whether the capture the hook must start cannot be started by this port.
pub(super) fn needs_python(env: &Env) -> bool {
    captures(env) && detached::target(env, Some(ENTRY)).is_none()
}

/// The text the hook prints; it reads standard input and starts the capture first when one is wanted.
pub(super) fn output(env: &Env, codex: bool) -> Vec<u8> {
    if captures(env) {
        let raw = input::decode(&input::read_stdin(input::DEADLINE));
        if let Some(target) = detached::target(env, Some(ENTRY)) {
            let claude = find_claude(env.vars());
            let mut args = vec!["auto", "--trigger", "pre-compact"];
            if !claude.is_empty() {
                args.extend(["--claude", &claude]);
            }
            let text = format!("{}\n", raw.trim_end_matches('\n'));
            let runner = env.get_exact(RUNNER).unwrap_or_default();
            detached::start(
                env,
                &target,
                &args,
                Some(&text),
                &[("MEM_RUNNER_OPTION", runner)],
            );
        }
    } else {
        input::drain_stdin(input::DEADLINE);
    }
    if codex {
        return Vec::new();
    }
    format!("{INSTRUCTION}\n").into_bytes()
}
