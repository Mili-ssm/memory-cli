"""SessionStart `session-index [status]`: the port of the plugin's `session-index.sh`.

Prints the CLI status line the launchers left (`cli-status` in the data folder), then the session start text. With
the argument `status` (a resumed session) it prints the status line only.

The options reach the engine through `os.environ`, as the bash exported them: the hook process is the hook's own, and
the engine reads the variables there (the store, the rules options, `MEM_HOST`), as does the sweep it starts.

The bash ran `timeout 4 mem session-index --hook`. Here the engine's `session_start` runs in process on a daemon
thread and the hook stops waiting `TIME_LIMIT` seconds after the handler started; on a time-out the fixed rules text
(`session.index_rules`, the engine's own constant) is printed instead and the process exit ends the thread. That
module is the only engine text this file imports at the top: the heavy command modules load on the worker thread."""

from __future__ import annotations

import argparse
import contextlib
import os
import subprocess
import sys
import threading
import time
from typing import TYPE_CHECKING

from memory_cli.core import config
from memory_cli.hooks import codex_options, store_env
from memory_cli.hooks.find_claude import find_claude
from memory_cli.session import index_rules

if TYPE_CHECKING:
    from pathlib import Path

    from memory_cli.hooks.input import HookInput

TIME_LIMIT = 4.0  # seconds, from the start of the handler
STATUS_FILE = "cli-status"
CHECK_FILE = "cli-check"
AUTO_CAPTURE = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
RUNNER = "CLAUDE_PLUGIN_OPTION_RUNNER"
LOADED_RULES = "CLAUDE_PLUGIN_OPTION_LOADED_RULES"
RULES_LAYOUT = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT"


def _state_dir() -> Path | None:
    return config.data_dir(os.environ)


def status_line() -> str:
    """The first line of `cli-status` when the file exists and that line is not empty, else ""."""
    folder = _state_dir()
    if folder is None:
        return ""
    try:
        lines = (folder / STATUS_FILE).read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return ""
    return lines[0] if lines else ""


def forget_failed_check() -> None:
    """Drop a cached `fail` verdict of the launcher's protocol check (its second tab field), so the next launcher
    call checks the CLI again; any other verdict stays."""
    folder = _state_dir()
    if folder is None:
        return
    cache = folder / CHECK_FILE
    try:
        fields = cache.read_text(encoding="utf-8").split("\n", 1)[0].split("\t")
        if len(fields) > 1 and fields[1] == "fail":
            cache.unlink()
    except (OSError, UnicodeDecodeError):
        return


def export_options(host: str) -> None:
    """Add what the bash exported to this process: the Codex options, the store, `loaded_rules`, `rules_layout`."""
    if host == "codex":
        os.environ["MEM_HOST"] = "codex"
        os.environ.update(codex_options.codex_options(os.environ))
    os.environ.update(store_env.store_env(os.environ))
    if os.environ.get(LOADED_RULES) == "false":
        os.environ["MEM_LOADED_RULES"] = "off"
    if (layout := os.environ.get(RULES_LAYOUT)) in {"grouped", "digest"}:
        os.environ["MEM_RULES_LAYOUT"] = str(layout)


def start_sweep(raw: str) -> None:
    """Start `mem-capture sweep [--claude PATH]` detached with the hook's input on its standard input; it captures
    sessions of this folder left open and never ended. Nothing waits on it and a failure to start it is ignored."""
    from memory_cli.core import resources  # ruff: ignore[import-outside-top-level]
    from memory_cli.core.platform import processes  # ruff: ignore[import-outside-top-level]

    command = [*resources.mem_command("mem-capture"), "sweep"]
    if claude := find_claude(os.environ):
        command += ["--claude", claude]
    env = resources.child_env({**os.environ, "MEM_RUNNER_OPTION": os.environ.get(RUNNER, "")})
    try:
        child = processes.popen_detached(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=env,
        )
    except OSError:
        return
    # on a thread: a child that does not read its input must not hold the session text
    threading.Thread(target=_feed, args=(child, raw), daemon=True, name="sweep-input").start()


def _feed(child: subprocess.Popen[bytes], raw: str) -> None:
    """Write the hook's input to the child's standard input and close it."""
    if child.stdin is None:
        return
    try:
        child.stdin.write(raw.encode("utf-8", errors="surrogateescape"))
    except OSError:
        pass  # the child exited or closed its input: nothing to hand over
    finally:
        with contextlib.suppress(OSError):
            child.stdin.close()


def _index(hook: HookInput, result: list[str]) -> None:
    """The engine's session text (what `mem session-index --hook` prints) for this hook's input."""
    try:
        from memory_cli.commands import common  # ruff: ignore[import-outside-top-level]
        from memory_cli.commands import hooks as engine  # ruff: ignore[import-outside-top-level]

        args = argparse.Namespace(root=common.resolve_root(None, os.environ), list=0, hook=True)
        result.append(engine.session_start(args, hook.payload or {}))
    except Exception:  # ruff: ignore[blind-except] - the hook never fails; the fallback text is printed
        return


def fallback(host: str) -> str:
    """The rules when the engine gave no text: the two heredocs of the bash hook."""
    if host == "codex":
        return f"{index_rules.INDEX_RULES_CODEX}\n{index_rules.STATUS_LINE_CODEX}"
    return f"{index_rules.INDEX_RULES}\n{index_rules.STATUS_LINE}"


def handle(hook: HookInput) -> int:
    began = time.monotonic()
    if hook.args[:1] == ("status",):
        if line := status_line():
            sys.stdout.write(line + "\n")
        return 0
    # as each bash step was guarded: a failure here never keeps the session text from following
    with contextlib.suppress(Exception):
        export_options(hook.host)
        if os.environ.get(AUTO_CAPTURE) == "true":
            start_sweep(hook.raw)
        forget_failed_check()
    result: list[str] = []
    worker = threading.Thread(target=_index, args=(hook, result), daemon=True, name="session-index")
    worker.start()
    worker.join(max(0.0, TIME_LIMIT - (time.monotonic() - began)))
    text = result[0].rstrip("\n") if not worker.is_alive() and result else ""
    if line := status_line():
        sys.stdout.write(line + "\n")
    sys.stdout.write((text or fallback(hook.host)) + "\n")
    return 0
