//! The detached `mem-capture sweep` (`start_sweep` of `hooks/session_index.py`): it captures the sessions of this
//! folder left open and never ended, with the hook's input on its standard input.

use super::super::detached;
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;

/// The console script the sweep runs.
pub(super) const ENTRY: &str = "mem-capture";

/// The arguments of the sweep: `sweep [--claude PATH]`.
fn arguments(claude: &str) -> Vec<&str> {
    let mut args = vec!["sweep"];
    if !claude.is_empty() {
        args.extend(["--claude", claude]);
    }
    args
}

/// Starts the sweep with `input` as its standard input and does not wait on it; a failure to start is ignored. `env`
/// is the hook's environment with the exports; the `runner` option reaches the sweep as `MEM_RUNNER_OPTION`.
pub(super) fn start(env: &Env, target: &detached::Target, input: &str, runner: &str) {
    let claude = find_claude(env.vars());
    detached::start(
        env,
        target,
        &arguments(&claude),
        Some(input),
        &[("MEM_RUNNER_OPTION", runner)],
    );
}

#[cfg(test)]
mod tests {
    use super::arguments;

    #[test]
    fn the_sweep_takes_the_claude_path_when_there_is_one() {
        assert_eq!(arguments(""), ["sweep"]);
        assert_eq!(
            arguments("/bin/claude"),
            ["sweep", "--claude", "/bin/claude"]
        );
    }
}
