"""Odd input where Python crashes or does something accidental: the Rust binary refuses it itself.

The refusal keeps Python's exit code, prints nothing on stdout, names what is wrong on stderr, writes nothing (files
and folders as before) and never hands over to `mem-py`. Python's own answer is run only for its exit code: its words
(a traceback, a half-done write) are not the contract.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

from parity.write_cli_world import LAUNCHER, Call, execute, reset, snapshot

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import Machine


def refused_naming(
    rig: tuple[list[str], list[str], Machine, Path],
    args: list[str],
    setup: Callable[[Path], None] | None,
    *names: str,
    exit_code: int | None = None,
) -> None:
    """The lone binary refuses `args` on the setup: Python's exit code (or `exit_code`), `names` in stderr, no write."""
    lone, _, machine, tmp_path = rig
    if exit_code is None:
        python_work = reset(machine, tmp_path / "python")
        if setup is not None:
            setup(python_work)
        [(exit_code, _, _)] = execute([str(LAUNCHER)], machine, python_work, [Call(args)])
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(args)])
    assert code == exit_code and code != 0, (code, exit_code, err)
    assert not out, out
    assert "mem-py" not in err, err
    for name in names:
        assert name in err, (name, err)
    assert snapshot(work) == before, "the binary wrote before it refused"
