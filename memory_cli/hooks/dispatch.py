"""Run one hook event. The dispatcher never exits non-zero (2 blocks the action in Claude Code) and never raises."""

from __future__ import annotations

import contextlib
import io
import os
import sys
import time
from typing import TYPE_CHECKING

from memory_cli.hooks import input as hook_input
from memory_cli.hooks import registry

if TYPE_CHECKING:
    from collections.abc import Sequence

HOSTS = ("claude", "codex")
HOST_ENV = "MEM_HOST"


def _fail(message: str) -> int:
    print(f"memory: hook: {message}", file=sys.stderr)
    return 0


def _host(argv: Sequence[str]) -> str | None:
    """The `--host` value (`--host V` or `--host=V`), else `MEM_HOST` (`codex` or `claude`), else `claude`; None for a bad `--host`."""
    for index, arg in enumerate(argv):
        if arg == "--host":
            value = argv[index + 1] if index + 1 < len(argv) else ""
        elif arg.startswith("--host="):
            value = arg.removeprefix("--host=")
        else:
            continue
        return value if value in HOSTS else None
    return "codex" if os.environ.get(HOST_ENV) == "codex" else "claude"


def _positional(argv: Sequence[str]) -> tuple[str, ...]:
    """The arguments after the event, without `--host V` / `--host=V`."""
    rest: list[str] = []
    skip = False
    for arg in argv[1:]:
        if skip:
            skip = False
        elif arg == "--host":
            skip = True
        elif not arg.startswith("--host="):
            rest.append(arg)
    return tuple(rest)


def _emit(text: str) -> None:
    """Write `text` as UTF-8 bytes with no newline translation (a Windows console encoding or text mode would change
    the bytes the bash hooks print); `surrogateescape` returns bytes a handler read undecodable unchanged. A stream
    without a byte buffer (a test double) gets the text."""
    buffer = getattr(sys.stdout, "buffer", None)
    if buffer is None:
        sys.stdout.write(text)
        sys.stdout.flush()
        return
    sys.stdout.flush()
    buffer.write(text.encode("utf-8", errors="surrogateescape"))
    buffer.flush()


def _hook(
    argv: Sequence[str],
    host: str,
    handler: registry.Handler,
    stdin_fd: int | None,
    deadline: float | None,
) -> int:
    event = argv[0]
    started = time.monotonic()
    limit = hook_input.STDIN_DEADLINE if deadline is None else deadline
    args = _positional(argv)
    no_input = event in registry.NO_INPUT or registry.NO_INPUT_ARGS.get(event) == (args or ("",))[0]
    raw = "" if no_input else hook_input.read_stdin(stdin_fd, limit)
    try:
        payload = hook_input.parse_payload(raw)
    except ValueError:
        if event not in registry.RAW_INPUT:
            return _fail(f"{event}: standard input is not JSON")
        payload = None
    printed = (
        io.StringIO()
    )  # written only when the handler succeeds: no partial output after a failure
    with contextlib.redirect_stdout(printed):
        hook = hook_input.HookInput(
            host,
            payload,
            raw,
            hook_input.project_folder(payload),
            hook_input.plugin_root(os.environ),
            started,
            args,
        )
        code = handler(hook)
    if code:
        return _fail(f"{event}: handler exited {code}")
    _emit(printed.getvalue())
    return 0


def run(argv: Sequence[str], stdin_fd: int | None = None, deadline: float | None = None) -> int:
    """`argv` is what follows `mem hook`: `<event> [--host claude|codex]`."""
    event = argv[0] if argv and not argv[0].startswith("-") else ""
    host = _host(argv)
    if host is None:
        return _fail("--host takes claude or codex")
    handler = registry.HANDLERS.get(event)
    if handler is None:
        return _fail(f"unknown event {event!r}")
    try:
        code = _hook(argv, host, handler, stdin_fd, deadline)
    except SystemExit as exc:
        return _fail(f"{event}: handler exited {exc.code}") if exc.code else 0
    except Exception as exc:  # ruff: ignore[blind-except] - a hook must never break the host session
        return _fail(f"{event}: {type(exc).__name__}: {exc}")
    return code
