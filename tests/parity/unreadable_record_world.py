"""The machine and the records of `test_unreadable_record_cli.py`: one project, a store with global memories, and a
readable partner record for the commands that take two."""

from __future__ import annotations

import os
from typing import TYPE_CHECKING

from parity.write_cli_world import Machine, init_project, pinned_env

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

OK = "---\nkind: lesson\nclaim: A readable lesson\ncreated: 2026-11-16\nobserved: 2\nstatus: active\n---\nBody.\n"
# what a record can fail with: a YAML error, no frontmatter, bytes that are not UTF-8
BROKEN: dict[str, bytes] = {
    "yaml-error": b"---\nclaim: [oops\n---\n",
    "no-frontmatter": b"no frontmatter at all\n",
    "not-utf8": b"---\nclaim: \xff\xfe\n---\n",
}
DENIED = "denied"  # a file the process may not read, made by `deny` once the machine is copied
# `chmod` bars nobody on Windows, and the superuser reads anything
CHMOD_BARS_READS = os.name != "nt" and (not hasattr(os, "geteuid") or os.geteuid() != 0)


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    project_folder = machine.project / ".memory"
    global_folder = machine.store / "memories"
    project_folder.mkdir()
    global_folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for folder, prefix in ((project_folder, ""), (global_folder, "g-")):
        (folder / f"{prefix}ok.md").write_bytes(OK.encode("utf-8"))
        (folder / f"{prefix}{DENIED}.md").write_bytes(OK.encode("utf-8"))
        for name, data in BROKEN.items():
            (folder / f"{prefix}{name}.md").write_bytes(data)
    return machine


def deny(*names: str) -> Callable[[Path], None]:
    """Setup: the records `names` (project or global, by handle) cannot be read."""

    def setup(work: Path) -> None:
        for name in names:
            home = work / "home"
            folder = (
                home / "store" / "memories" if name.startswith("g-") else home / "proj" / ".memory"
            )
            (folder / f"{name}.md").chmod(0)

    return setup
