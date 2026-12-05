"""What several hook handlers do the same way: take the host's options and start the capture (ADR 0038)."""

from __future__ import annotations

import os

from memory_cli.hooks import codex_options, detached

AUTO_CAPTURE = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
RUNNER = "CLAUDE_PLUGIN_OPTION_RUNNER"
AUTO_SETTLE = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE"
AUTO_SETTLE_MINUTES = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE_MINUTES"
RULES_LAYOUT = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT"
RULES_LAYOUTS = (
    "grouped",
    "digest",
)  # the values of `rules_layout` that switch `MEM_RULES_LAYOUT`; any other is flat


def apply_host_options(host: str) -> None:
    """On Codex: mark the host and add the options its config files hold to this process's environment."""
    if host == "codex":
        os.environ["MEM_HOST"] = "codex"
        os.environ.update(codex_options.codex_options(os.environ))


def runner_env() -> dict[str, str]:
    """The environment for a child that starts a model run: the `runner` option reaches it as `MEM_RUNNER_OPTION`."""
    return {**os.environ, "MEM_RUNNER_OPTION": os.environ.get(RUNNER, "")}


def start_capture(trigger: str, raw: str, claude: str, env: dict[str, str]) -> None:
    """With the option `auto_capture` exactly `true`, start `mem-capture auto --trigger <trigger> [--claude PATH]`
    detached with the hook's input on its standard input."""
    if os.environ.get(AUTO_CAPTURE) != "true":
        return
    command = ["auto", "--trigger", trigger]
    if claude:
        command += ["--claude", claude]
    # the bash read the input into a variable (trailing newlines dropped) and fed it back with one newline
    detached.start("mem-capture", command, raw.rstrip("\n") + "\n", env)
