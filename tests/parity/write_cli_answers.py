"""The assertion for a call the binary answers on its own, where its words need not be Python's."""

from __future__ import annotations

from typing import TYPE_CHECKING

from parity.write_cli_world import execute, reset, snapshot

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.write_cli_world import Call, Machine


def answered(  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    lone: list[str],
    machine: Machine,
    tmp_path: Path,
    call: Call,
    setup: Callable[[Path], None] | None,
    code: int,
    said: str,
) -> tuple[str, str]:
    """Exit `code` and `said` in the output; a refusal prints nothing on standard output and writes nothing but what is
    local to the machine (the data and config folders, a recovery folder and its lock)."""
    work = reset(machine, tmp_path / "answered")
    if setup is not None:
        setup(work)
    before = _shared(work)
    [(got, out, err)] = execute(lone, machine, work, [call])
    text = (err if code else out + err).replace("\\", "/")  # Windows prints its own separator
    assert got == code and said in text, (got, out, err)
    if code:
        after = _shared(work)
        changed = sorted(key for key in {*before, *after} if before.get(key) != after.get(key))
        assert not out, (out, err)
        assert not changed, (changed, err)
    return out, err


def _shared(work: Path) -> dict:
    return {
        key: value
        for key, value in snapshot(work).items()
        if not key.startswith(("home/data", "home/config")) and "-recovery/" not in key
    }
