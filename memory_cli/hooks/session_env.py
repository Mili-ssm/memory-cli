"""SessionStart `session-env`: the port of the plugin's `session-env.sh` (Claude only).

Hands the plugin options to the session's shell commands (they do not receive plugin options) by appending exports
to `CLAUDE_ENV_FILE`, and to the config files `mem` falls back on (`hook_record`). With no `store` option and no
`store` config file it makes the default store on the first run (`mem init`, a subprocess bounded to `INIT_LIMIT`)
and hands that one over. Silent, always exit 0; the hook's time-out in `hooks.json` is 5 s. The bash counted whole
seconds with `SECONDS`; the settle log gets what is left of `BUDGET`, at most `SETTLE_LIMIT`, and only when that is
at least 1 s. The export order is the bash's, so the env file is byte-identical.

Imports of the heavy modules are lazy (the hook's fast start). Takes input that is not JSON (`registry.RAW_INPUT`)."""

from __future__ import annotations

import contextlib
import os
import subprocess
import time
from typing import TYPE_CHECKING

from memory_cli.core import config
from memory_cli.hooks import env_file, hook_record, store_env
from memory_cli.hooks.find_claude import find_claude

if TYPE_CHECKING:
    from collections.abc import Sequence

    from memory_cli.hooks.input import HookInput

INIT_LIMIT = 3.0  # seconds
BUDGET = 4  # whole seconds of the hook's 5 s time-out that init and settle log share
SETTLE_LIMIT = 2.0  # seconds
RUNNER = "CLAUDE_PLUGIN_OPTION_RUNNER"
DEPTH = "CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH"
LAYOUT = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT"
AUTO_SETTLE = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE"
AUTO_SETTLE_MINUTES = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE_MINUTES"
DEPTHS = ("memory", "contrast", "deep")
LAYOUTS = ("grouped", "digest")


def _export(name: str, value: str) -> None:
    env_file.export(os.environ, name, value)


def _run_bounded(args: Sequence[str], limit: float, env: dict[str, str]) -> None:
    """Run `mem args` with its streams closed for at most `limit` seconds, then kill its whole tree (the bash
    `timeout`). A start that fails is ignored."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    try:
        child = processes.popen_detached(
            [*resources.mem_command(), *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=resources.child_env(env),
        )
    except Exception:  # ruff: ignore[blind-except] - a start that fails in any way never disturbs the session
        return
    try:
        child.wait(timeout=limit)
    except subprocess.TimeoutExpired:
        processes.kill_tree(child)
        with contextlib.suppress(subprocess.TimeoutExpired):
            child.wait(timeout=1)


def _default_store() -> str:
    """Make the default store when its marker is missing (an init cut short is finished at the next start), and
    return its folder, "" when there is none."""
    if config.default_store_path(os.environ) is None:  # no data folder: `mem init` could only fail
        return ""
    if not store_env.default_store_dir(os.environ):
        _run_bounded(["init"], INIT_LIMIT, dict(os.environ))
    return store_env.default_store_dir(os.environ)


def _sync(name: str, value: str, variable: str) -> None:
    if exported := hook_record.sync_option_file(os.environ, name, value, variable):
        _export(*exported)


def _export_store(option_store: str) -> None:
    _sync("store", option_store, "MEM_STORE")
    if option_store:
        return
    # a `store` config file that names a store is `mem`'s to resolve: no default store is exported over it
    if named := store_env.config_store(os.environ) or _default_store():
        _export("MEM_STORE", named)


def _export_choices(claude: str) -> None:
    """The runner, the `claude` binary, the research depth and the rules layout. The runner is MEM_RUNNER_OPTION,
    never MEM_RUNNER: the `runner` config file and `--runner` must outrank it."""
    if runner := os.environ.get(RUNNER):
        _export("MEM_RUNNER_OPTION", runner)
    if claude:
        _export("MEM_CLAUDE", claude)
    if os.environ.get(DEPTH) in DEPTHS:
        _export("MEM_RESEARCH_DEPTH", os.environ[DEPTH])
    if os.environ.get(LAYOUT) in LAYOUTS:
        _export("MEM_RULES_LAYOUT", os.environ[LAYOUT])


def _settle(started: float, option_store: str, memories: str, claude: str) -> None:
    """Background settling (option `auto_settle`, exactly `true`): the variables that let the write path of this
    session's shell commands start a settling run, then `settle log`, which creates the settle state and records the
    memories that exist as judged, so the first write after the option is turned on is not taken as already judged."""
    _export("MEM_SETTLE_AUTO", "1")
    _export("MEM_SETTLE_MINUTES", os.environ.get(AUTO_SETTLE_MINUTES) or "30")
    if claude:
        _export("MEM_SETTLE_CLAUDE", claude)
    store = (
        option_store
        or store_env.config_store(os.environ)
        or store_env.default_store_dir(os.environ)
    )
    left = BUDGET - int(time.monotonic() - started)  # whole seconds, as bash `SECONDS`
    if store and left >= 1:
        _run_bounded(
            ["settle", "log"],
            min(SETTLE_LIMIT, left),
            {**os.environ, "MEM_STORE": store, "MEM_MEMORIES": memories},
        )


def handle(hook: HookInput) -> int:
    del hook
    started = time.monotonic()
    option_store = os.environ.get(store_env.OPTION_STORE, "")
    memories = os.environ.get(store_env.OPTION_MEMORIES, "")
    _export_store(option_store)
    _sync("memories", memories, "MEM_MEMORIES")
    claude = find_claude(os.environ)
    _export_choices(claude)
    if os.environ.get(AUTO_SETTLE) == "true":
        _settle(started, option_store, memories, claude)
    return 0
