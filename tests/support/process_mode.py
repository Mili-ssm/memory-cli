"""`MEM_IMPL=python-process`: the CLI-level tests run `mem` as a process, the way a Rust binary would be.

`mem.main(argv)` and `launch.run_entry` start `python -m memory_cli [--bin NAME] argv` with the test's current
environment (plus the pinned day as `MEM_TODAY`), working folder and standard input. What the process prints reaches
`sys.stdout` and `sys.stderr`, so `capsys` and `capfd` see it; the exit code is the return value. A test that needs the
engine in its own process carries `pytest.mark.inprocess_only` and is skipped in this mode."""

import os
import subprocess
import sys
from collections.abc import Callable

from memory_cli.core import resources
from support import clock

VARIABLE = "MEM_IMPL"
MODE = "python-process"
MARKER = "inprocess_only"
TIMEOUT = 300


_ENABLED = (
    os.environ.get(VARIABLE) == MODE
)  # read once: the per-test environment drops every `MEM_*` variable


def enabled() -> bool:
    return _ENABLED


def entry_name(main: Callable[..., int | None]) -> str | None:
    """The `--bin` name of an entry's `main` (`memory_cli.entry.auto` is `mem-auto`); None for `mem`."""
    module = getattr(main, "__module__", "")
    if module.startswith("memory_cli.entry."):
        return "mem-" + module.rsplit(".", 1)[1]
    return None


def run(
    entry: str | None, argv: list[str], env: dict[str, str], cwd: str | None, stdin: str
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [*resources.mem_command(entry), *argv],
        env=clock.child_env(resources.child_env(env)),
        cwd=cwd,
        input=stdin,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=TIMEOUT,  # a hung engine fails the test (`TimeoutExpired`) instead of stalling the run
        check=False,
    )


def _stdin() -> str:
    """What the test put on `sys.stdin` (a patched stream); never the terminal (`pytest -s`) or pytest's capture."""
    try:
        if sys.stdin.isatty():
            return ""
        return sys.stdin.read()
    except (OSError, ValueError):  # pytest's captured stdin refuses to be read
        return ""


def _is_argparse_exit(argv: list[str], done: subprocess.CompletedProcess[str]) -> bool:
    """argparse ends the process with `SystemExit` where `main` would return: a usage error (2, with a `usage:` line) and `--help` or `--version` (0). A process shows the same exit code, so this is read from the output."""
    if done.returncode == 2:
        return any(line.startswith("usage:") for line in done.stderr.splitlines())
    return done.returncode == 0 and any(a in {"-h", "--help", "--version"} for a in argv)


def mem_main(argv: list[str] | None = None) -> int:
    """Stands in for `memory_cli.mem.main`: the same call, in a process."""
    done = run(None, list(argv or []), dict(os.environ), None, _stdin())
    sys.stdout.write(done.stdout)
    sys.stderr.write(done.stderr)
    if _is_argparse_exit(argv or [], done):
        raise SystemExit(done.returncode)
    return done.returncode
