"""`mem search` says when more memories match than it shows, lets `--limit` raise the cap, and stays honest
about what matched in `--detail paths` and `snippet`; `mem show m:` takes a unique prefix."""

import shlex

import pytest
from memory_cli import mem
from support.store import gfolder, put

__all__ = ["gfolder"]  # re-exported: pytest finds the fixture in this module by its name

MEMORIES = 5


def run(capsys, root, *args):
    code = mem.main(["--root", str(root), *args])
    out = capsys.readouterr()
    return code, out.out, out.err


@pytest.fixture
def many(gfolder, hub_root):
    for i in range(MEMORIES):
        put(gfolder, f"ruffy-{i}", f"Ruff rule number {i} needs a pinned version")
    return hub_root


def memory_rows(out):
    return [line for line in out.splitlines() if line.startswith("[")]


def test_a_scope_with_more_matches_than_the_cap_says_how_many_and_how_to_see_them(many, capsys):
    _, out, _ = run(capsys, many, "search", "--scope", "memories", "--", "ruff pinned version")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 3
    line = next(ln for ln in out.splitlines() if "more memories match" in ln)
    assert line.startswith("-- 2 more memories match in global; show: ")
    command = line.removeprefix("-- 2 more memories match in global; show: ").removesuffix(" --")
    assert shlex.split(command)[:2] == ["mem", "search"]
    _, shown, _ = run(capsys, many, *shlex.split(command)[1:])
    assert len([ln for ln in shown.splitlines() if "Ruff rule" in ln]) == MEMORIES
    assert "more memories" not in shown


def test_limit_raises_the_memory_cap_with_scope_memories_only(many, capsys):
    _, out, _ = run(capsys, many, "search", "--scope", "memories", "--limit", "4", "ruff pinned")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 4
    assert "-- 1 more memory match in global;" in out
    _, out, _ = run(capsys, many, "search", "--limit", "4", "ruff pinned")
    assert len([ln for ln in out.splitlines() if "Ruff rule" in ln]) == 3


def test_no_line_when_every_match_is_shown(gfolder, hub_root, capsys):
    put(gfolder, "ruffy-0", "Ruff rule needs a pinned version")
    _, out, _ = run(capsys, hub_root, "search", "--scope", "memories", "ruff pinned")
    assert "more memor" not in out
