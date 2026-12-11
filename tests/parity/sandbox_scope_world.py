"""The machine of `test_sandbox_scope_cli.py` for the handle-based writes: one project that has a parent, a child and
a linked store folder, each holding memories of its own, so a sandboxed session (which reads only `.memory/` of the
project) and a session that is not sandboxed act on different records.

Layout under `home`: `ws/.memory` (parent), `ws/proj/.memory` (the project, a git repository whose remote matches the
link), `ws/proj/child/.memory` (a registered child), `store/projects/demo` (the link of `ws/proj`: the remote of `ws/proj` matches it, so a session that is not sandboxed reads and writes
there, not in `ws/proj/.memory`) and
`store/memories` (the global folder).
"""

from __future__ import annotations

import datetime
import json
import subprocess
from typing import TYPE_CHECKING, Any

from parity.write_cli_world import TODAY, Machine, pinned_env

if TYPE_CHECKING:
    from pathlib import Path

REMOTE = "github.com/acme/demo"
HERE = "ws/proj"


def day(offset: int) -> str:
    return (TODAY + datetime.timedelta(days=offset)).isoformat()


def record(claim: str, *, kind: str = "lesson", **extra: Any) -> str:
    """A memory file as the engine writes it (frontmatter keys in the writer's order), plus `extra` raw lines."""
    lines = ["---", f"kind: {kind}", f"claim: {claim}", f"created: {day(-20)}", "observed: 2"]
    lines.append(f"status: {extra.pop('status', 'active')}")
    lines += [f"{key}: {value}" for key, value in extra.items()]
    return "\n".join([*lines, "---", "Body line.", ""])


PENDING = {
    "origin": "transcript",
    "sources": "\n- session s1",
    "owner_confirmed": day(-3),
    "triage": "pending",
    "triage_reason": "'looks local'",
}
TRANSCRIPT = {"origin": "transcript", "sources": "\n- session s1"}
OWN = {
    "own-lesson": record("A lesson of the project itself"),
    "own-two": record("A second lesson of the project"),
    "own-edit": record("A lesson that gets reworded"),
    "own-pending": record("A project lesson awaiting triage", **PENDING),
    "own-transcript": record("A transcript lesson of the project", **TRANSCRIPT),
}
PARENT = {"parent-lesson": record("A lesson of the parent project")}
CHILD = {"child-lesson": record("A lesson of the child project")}
LINKED = {
    "linked-lesson": record("A lesson of the linked store folder"),
    "linked-two": record("A second lesson of the linked store folder"),
    "linked-pending": record("A linked lesson awaiting triage", **PENDING),
    "linked-transcript": record("A transcript lesson of the linked store folder", **TRANSCRIPT),
}
GLOBAL = {
    "g-lesson": record("A global lesson"),
    "g-pending": record("A global lesson awaiting triage", **PENDING),
}


def _put(folder: Path, texts: dict[str, str]) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    for name, text in texts.items():
        (folder / f"{name}.md").write_bytes(text.encode("utf-8"))


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    home = root / "home"
    project = home / "ws" / "proj"
    _put(home / "ws" / ".memory", PARENT)
    _put(project / ".memory", OWN)
    _put(project / "child" / ".memory", CHILD)
    git = [
        *("git", "-c", "user.name=t", "-c", "user.email=t@t"),
        *("-c", "maintenance.auto=false", "-c", "gc.auto=0", "-C", str(project)),
    ]
    subprocess.run([*git, "init", "-q", "-b", "main"], check=True, capture_output=True)
    subprocess.run(
        [*git, "commit", "-q", "--allow-empty", "-m", "x"], check=True, capture_output=True
    )
    subprocess.run(
        [*git, "config", "remote.origin.url", f"https://{REMOTE}.git"],
        check=True,
        capture_output=True,
    )
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    _put(machine.store / "memories", GLOBAL)
    linked = machine.store / "projects" / "demo"
    _put(linked, LINKED)
    link = f"link:\n  remotes: {json.dumps([REMOTE])}\n"
    (linked / "mem-project.yaml").write_text(link, encoding="utf-8", newline="\n")
    registry = {"child": {"path": str(project / "child"), "seen": "2026-12-01"}}
    machine.data.mkdir(parents=True)
    (machine.data / "projects.json").write_text(
        json.dumps(registry, indent=2) + "\n", encoding="utf-8", newline="\n"
    )
    return machine
