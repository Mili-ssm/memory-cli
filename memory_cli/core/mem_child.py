"""Running `mem` from a background job: the command, a child call that retries on the busy exit, the environment of the
headless sessions, the default store and the history commit.

Standard library and `core` only."""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING

from memory_cli.core import config, resources, write_lock

if TYPE_CHECKING:
    from pathlib import Path

MEM = resources.mem_command()


def mem(
    store: Path, env: dict, *args: str, stdin: str | None = None
) -> subprocess.CompletedProcess[str]:
    child_env = resources.child_env({**env, "MEM_STORE": str(store)})

    def run() -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [*MEM, *args],
            env=child_env,
            input=stdin,
            capture_output=True,
            text=True,
            encoding="utf-8",
            cwd=store,
            check=False,
        )

    done = write_lock.run_retrying(run, exit_of=lambda d: d.returncode)
    assert done is not None  # `run` always returns a process
    return done  # a final exit 6 reaches the caller with mem's own message on stderr


def default_store() -> Path | None:
    """The store `mem` falls back to: MEM_STORE, the config file, else the marked default store."""
    return config.resolve_store(None, os.environ)


def session_env(store: Path) -> dict:
    """The environment of the headless sessions and of the `mem` calls: aimed at `store` only; the installed
    plugin's `bin/` is dropped from PATH so the sessions run this plugin's `mem`."""
    env = {
        k: v
        for k, v in os.environ.items()
        if k not in {"MEM_STORE", "MEM_MEMORIES", "MEM_PROJECT"}
        and not k.startswith("CLAUDE_PLUGIN_OPTION_")
    }
    env["PATH"] = os.pathsep.join(
        p
        for p in env.get("PATH", "").split(os.pathsep)
        if "/plugins/cache/" not in p.replace("\\", "/")
    )
    env["MEM_STORE"] = str(store)
    return env


def history_commit(store: Path, env: dict, message: str, log) -> None:
    if not (store / ".git").exists():
        return
    done = mem(store, env, "history", "commit", "-m", message)
    log(
        f"history commit ({message}): exit {done.returncode} {done.stdout.strip()} {done.stderr.strip()}"
    )
