"""Running `mem` from a background job: the command, a child call that retries on the busy exit, the environment of the
headless sessions, the default store and the history commit.

Standard library and `core` only."""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING

from memory_cli.core import config, resources, write_lock
from memory_cli.core.platform import executables

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

MEM = resources.mem_command()


def run(  # ruff: ignore[too-many-arguments]  # the keyword-only extras are the contract of every caller
    args: list[str],
    env: dict,
    *,
    cwd: Path | None = None,
    stdin: str | None = None,
    timeout: float | None = None,
    note: Callable[[str], None] | None = None,
) -> subprocess.CompletedProcess[str] | None:
    """The `mem` child `args` (the whole argv, command included) under `env`, again while it exits busy on the write
    lock (`write_lock.run_retrying`). None when it could not run (`OSError`) or ran past `timeout`; `note` hears the
    retries and that failure. The only caller of `run_retrying`: every `mem` child retries the same way."""
    child_env = resources.child_env(env)

    def attempt() -> subprocess.CompletedProcess[str] | None:
        try:
            return subprocess.run(
                args,
                env=child_env,
                input=stdin,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                cwd=cwd,
                timeout=timeout,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as exc:
            if note is not None:
                note(f"mem could not run ({type(exc).__name__})")
            return None

    return write_lock.run_retrying(attempt, exit_of=lambda d: d.returncode, note=note)


def mem(
    store: Path, env: dict, *args: str, stdin: str | None = None
) -> subprocess.CompletedProcess[str]:
    done = run([*MEM, *args], {**env, "MEM_STORE": str(store)}, cwd=store, stdin=stdin)
    if done is None:
        raise OSError("mem could not run")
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
    return executables.harden_env(env)


def history_commit(store: Path, env: dict, message: str, log) -> None:
    if not (store / ".git").exists():
        return
    done = mem(store, env, "history", "commit", "-m", message)
    log(
        f"history commit ({message}): exit {done.returncode} {done.stdout.strip()} {done.stderr.strip()}"
    )
