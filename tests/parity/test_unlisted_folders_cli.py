"""A note folder that cannot be listed stops every command that writes notes, syntheses or listings, before the first
write: a note the command does not see is one it would not keep in step. `rename`, `unify` and `note` have their own
cases."""

from __future__ import annotations

import os
import stat
from typing import TYPE_CHECKING

import pytest
from parity.write_cli_world import Call, Machine, execute, init_project, pinned_env, reset, snapshot

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(os.name == "nt", reason="Windows keeps no unlistable folders"),
    pytest.mark.skipif(
        hasattr(os, "geteuid") and os.geteuid() == 0, reason="root reads everywhere"
    ),
]

LOCKED = "knowledge/locked"


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    (store / LOCKED).mkdir(parents=True)
    (store / "syntheses").mkdir()
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8")
    (store / "topics.yaml").write_text("cache: {}\n", encoding="utf-8")
    (store / "syntheses" / "queues.md").write_text(
        "---\ntitle: Queues\ntopics: [cache]\nupdated: '2026-12-01'\n---\n\nQueues.\n",
        encoding="utf-8",
    )
    (machine.project / "rows.txt").write_text("n1\tskip\n", encoding="utf-8")
    (machine.project / "bundle").mkdir()
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("unlisted"))


CALLS = {
    "new": ["new", "knowledge", "--claim", "A claim", "--slug", "a-claim", "--topics", "cache",
            "--confidence", "low", "--level", "basic", "--origin", "research"],
    "synthesis-new": ["synthesis", "new", "--title", "T", "--topics", "cache", "--slug", "t"],
    "synthesis-split": ["synthesis", "split", "--recover"],
    "synthesis-integrate": ["synthesis", "integrate", "rows.txt"],
    "synthesis-add": ["synthesis", "add", "s:queues", "--section", "Hot path",
                      "--body-file", "rows.txt"],
    "synthesis-split-apply": ["synthesis", "split", "--apply", "rows.txt"],
    "synthesis-integrate-recover": ["synthesis", "integrate", "--recover"],
    "import": ["import", "bundle"],
    "import-recover": ["import-recover"],
    "fetch-sources": ["fetch-sources"],
    "index": ["index"],
    "restore": ["restore", "s:queues"],
}  # fmt: skip


@pytest.mark.parametrize("args", CALLS.values(), ids=CALLS.keys())
def test_a_note_folder_that_cannot_be_listed_stops_the_write(lone, machine, tmp_path, args):
    work = reset(machine, tmp_path / "m")
    folder = work / "home" / "store" / LOCKED
    before = snapshot(work)
    folder.chmod(0)
    try:
        [(code, out, err)] = execute(lone, machine, work, [Call(args)])
    finally:
        folder.chmod(stat.S_IRWXU)
    assert (code, out) == (2, ""), err
    assert "locked" in err and "Permission denied" in err, err
    assert kept(snapshot(work)) == kept(before)


def kept(seen):
    """Without the data folder, which only holds what is local to the machine."""
    return {path: value for path, value in seen.items() if not path.startswith("home/data")}
