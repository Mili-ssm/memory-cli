"""SessionEnd `session-end`: the port of the plugin's `session-end.sh`.

Silent, always exit 0, and quick: Claude Code gives all SessionEnd hooks one shared 1.5 s budget. In order: on Codex the
options from the config files, the store env, then (option `auto_capture` exactly `true`) `mem-capture auto --trigger
session-end [--claude PATH]` detached with the hook's input on its standard input, then ONE detached tail process
(`mem hook session-end --tail ...`, the bash `setsid nohup bash -c` wrapper) and return. The tail commits the store
(`history commit --hook --detached`, bounded to `COMMIT_LIMIT`, its tree killed after that), then starts `mem-auto run`
and `mem-settle run --minutes 0` together and waits for both; each is started only when its option is exactly `true`
and a store is set (`--auto` / `--settle` flags, decided in the hook as the bash did). The tail reads no standard input
(`registry.NO_INPUT_ARGS`), prints nothing and never raises. Takes input that is not JSON (`registry.RAW_INPUT`)."""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING

from memory_cli.hooks import codex_options, detached, store_env
from memory_cli.hooks.find_claude import find_claude

if TYPE_CHECKING:
    from collections.abc import Sequence

    from memory_cli.hooks.input import HookInput

AUTO_CAPTURE = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
AUTO_CURATION = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION"
AUTO_SETTLE = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE"
RUNNER = "CLAUDE_PLUGIN_OPTION_RUNNER"
TAIL = "--tail"
COMMIT_LIMIT = 30.0  # seconds, the bash `timeout 30`
COMMIT = ("history", "commit", "--hook", "--detached")


def handle(hook: HookInput) -> int:
    if hook.args[:1] == (TAIL,):
        _tail(hook.args[1:])
        return 0
    if hook.host == "codex":
        os.environ["MEM_HOST"] = "codex"
        os.environ.update(codex_options.codex_options(os.environ))
    os.environ.update(store_env.store_env(os.environ))
    env = {**os.environ, "MEM_RUNNER_OPTION": os.environ.get(RUNNER, "")}
    claude = find_claude(os.environ)
    if os.environ.get(AUTO_CAPTURE) == "true":
        command = ["auto", "--trigger", "session-end"]
        if claude:
            command += ["--claude", claude]
        # the bash read the input into a variable (trailing newlines dropped) and fed it back with one newline
        detached.start("mem-capture", command, hook.raw.rstrip("\n") + "\n", env)
    detached.start(None, _tail_command(claude), None, env)
    return 0


def _tail_command(claude: str) -> list[str]:
    """`mem hook session-end --tail` with what the hook decided: the `claude` path and which automatic runs follow."""
    command = ["hook", "session-end", TAIL]
    if claude:
        command += ["--claude", claude]
    if os.environ.get("MEM_STORE"):
        if os.environ.get(AUTO_CURATION) == "true":
            command.append("--auto")
        if os.environ.get(AUTO_SETTLE) == "true":
            command.append("--settle")
    return command


def _tail(args: Sequence[str]) -> None:
    """The detached part: the commit, then the automatic runs together. Never raises."""
    try:
        _commit_then_runs(args)
    except Exception:  # ruff: ignore[blind-except] - the tail runs after the session: nothing to tell, nothing to break
        return


def _commit_then_runs(args: Sequence[str]) -> None:
    claude = args[args.index("--claude") + 1] if "--claude" in args[:-1] else ""
    detached.run_bounded(COMMIT, COMMIT_LIMIT, os.environ)
    store = os.environ.get("MEM_STORE", "")
    runs = [
        _start(script, ["run", "--store", store, *extra], claude)
        for flag, script, extra in (
            ("--auto", "mem-auto", []),
            ("--settle", "mem-settle", ["--minutes", "0"]),
        )
        if flag in args
    ]
    for child in runs:
        if child is not None:
            child.wait()


def _start(script: str, args: list[str], claude: str) -> subprocess.Popen[bytes] | None:
    """Start the console script detached; None when it cannot start (the other run still goes ahead)."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    if claude:
        args = [*args, "--claude", claude]
    try:
        return processes.popen_detached(
            [*resources.mem_command(script), *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=resources.child_env(os.environ),
        )
    except Exception:  # ruff: ignore[blind-except] - a start that fails in any way is ignored
        return None
