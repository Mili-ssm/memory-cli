"""A refusal the lone binary words itself: the exit status, the values it names, and nothing written."""

from __future__ import annotations

from typing import TYPE_CHECKING

from parity.write_cli_world import execute, reset, snapshot

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence
    from pathlib import Path

    from parity.write_cli_world import Call, Machine


def kept(files: dict) -> dict:
    """The files of a snapshot but the usage log and the registry, which record a refused call too."""
    return {name: data for name, data in files.items() if not name.startswith("home/data")}


def refused_natively(  # ruff: ignore[too-many-arguments, too-many-positional-arguments]
    lone: list[str],
    machine: Machine,
    tmp_path: Path,
    calls: list[Call],
    names: Sequence[str],
    setup: Callable[[Path], None] | None = None,
    *,
    code: int | None = 2,
) -> str:
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = kept(snapshot(work))
    results = execute(lone, machine, work, calls)
    assert kept(snapshot(work)) == before, "the binary wrote before it refused"
    got, out, err = results[-1]
    assert got == code if code is not None else got != 0, (got, out, err)
    assert not out, (got, out, err)
    assert "mem-py" not in err and all(name in err for name in names), err
    return err
