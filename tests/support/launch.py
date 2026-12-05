"""In-process stand-ins for the engine processes: `run_entry(main, argv)` for an entry, and the `bin/mem` calls of
`core.mem_child.mem` as `mem.main(argv)`."""

import contextlib
import io
import itertools
import os
import subprocess
import sys
import time
import traceback
from collections.abc import Callable
from pathlib import Path

from memory_cli import mem
from memory_cli.core import resources
from support import process_mode

MEM = resources.mem_command()  # the argv prefix the engine starts `mem` with
RUN_STAMP = "%Y%m%d-%H%M%S"  # the run folder name of the settle, corroborate and auto runs: second and process id
_RUN_STAMPS = (
    itertools.count()
)  # one count for the whole process: a run folder name never repeats across tests


def unique_run_folders(patch) -> None:
    """Runs of one process within a second would share a run folder (named by second and process id): suffix each
    stamp with a process-wide count. `patch` is the test's `MonkeyPatch`, which undoes it."""
    real_strftime = time.strftime
    patch.setattr(
        time,
        "strftime",
        lambda fmt, *a: (
            real_strftime(fmt, *a) + (f"-{next(_RUN_STAMPS)}" if fmt == RUN_STAMP else "")
        ),
    )


def run_entry(  # ruff: ignore[too-many-arguments]  # the keywords mirror a process: env, cwd, stdin
    main: Callable[[list[str]], int | None],
    argv: list[str],
    *,
    env: dict | None = None,
    cwd: Path | None = None,
    stdin: str | None = None,
    sets: tuple[str, ...] = (),
) -> subprocess.CompletedProcess[str]:
    """Run `main(argv)` as its process would: `env` (default: the current one) is the whole environment, `cwd` the
    working folder, `stdin` the standard input, and the output and the exit code come back. The environment and the
    folder must be the same when `main` returns (but for the variables in `sets`, which the entry pins on purpose,
    such as `MEM_RUNNER` for `--runner`), and are restored after the call, also on an error."""
    env = dict(os.environ if env is None else env)
    if (
        process_mode.enabled()
    ):  # the engine in a process of its own: nothing to restore, the sets stay in the child
        done = process_mode.run(
            process_mode.entry_name(main),
            list(argv),
            env,
            str(cwd) if cwd else None,
            stdin or "",
        )
        return subprocess.CompletedProcess(list(argv), done.returncode, done.stdout, done.stderr)
    saved_env, saved_cwd, saved_stdin = dict(os.environ), Path.cwd(), sys.stdin
    folder = cwd or saved_cwd
    out, err = io.StringIO(), io.StringIO()
    try:
        os.environ.clear()
        os.environ.update(env)
        os.chdir(folder)
        sys.stdin = io.StringIO(stdin or "")
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                code = main(list(argv))
            except SystemExit as stop:
                if isinstance(stop.code, int) or stop.code is None:
                    code = stop.code or 0
                else:  # a process prints the message to stderr and exits 1
                    print(stop.code, file=sys.stderr)
                    code = 1
            except Exception:  # ruff: ignore[blind-except]  # a process prints the traceback to stderr and exits 1
                traceback.print_exc()
                code = 1
        left = {k: v for k, v in os.environ.items() if k not in sets}
        assert left == {k: v for k, v in env.items() if k not in sets}, (
            "the entry changed the environment"
        )
        assert Path.cwd() == folder.resolve(), "the entry changed the working folder"
    finally:
        sys.stdin = saved_stdin
        os.chdir(saved_cwd)
        os.environ.clear()
        os.environ.update(saved_env)
    return subprocess.CompletedProcess(list(argv), int(code or 0), out.getvalue(), err.getvalue())


def inprocess_run(
    args: list[str], env: dict, cwd: Path, stdin: str | None = None
) -> subprocess.CompletedProcess[str]:
    """Run `mem *args` as a `bin/mem` process would: `run_entry` on `mem.main`."""
    return run_entry(mem.main, args, env=env, cwd=cwd, stdin=stdin)


def inprocess_mem(
    store: Path, env: dict, *args: str, stdin: str | None = None
) -> subprocess.CompletedProcess[str]:
    """`inprocess_run` as `core.mem_child.mem` calls it: `store` is the working folder and `MEM_STORE`."""
    return inprocess_run(list(args), {**env, "MEM_STORE": str(store)}, store, stdin)


def mem_run(*args, env=None, cwd=None, stdin=None):
    """`bin/mem *args` in-process, with `env` (default: the test's environment) as the whole environment."""
    return inprocess_run(
        list(args), dict(os.environ if env is None else env), cwd or Path.cwd(), stdin
    )


def dispatch_mem(real_run, run_mem=mem_run):
    """A `subprocess.run` that answers the `bin/mem` calls with `run_mem` (in-process) and leaves any other command
    (a fake `claude`) to `real_run`."""

    def dispatch(command, *a, **kw):
        # a `--bin NAME` entry is a process of its own, not a `mem` call
        if list(command[: len(MEM)]) == MEM and command[len(MEM) : len(MEM) + 1] != ["--bin"]:
            done = run_mem(
                *command[len(MEM) :], env=kw.get("env"), cwd=kw.get("cwd"), stdin=kw.get("input")
            )
            return subprocess.CompletedProcess(command, done.returncode, done.stdout, done.stderr)
        return real_run(command, *a, **kw)

    return dispatch
