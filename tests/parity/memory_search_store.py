"""A deterministic home for the `search` differential test (Task 10c2 of the Rust port plan).

`build(root)` writes one machine: a project in a git repository, below two workspace folders that share a name and
a linked worktree whose main repository holds memories, a child project in the registry, a global store, and
settings files that set `forget_after` at every layer. Memories sit on the edges of what search decides: live, cold,
forgotten and ended on the very day of each `forget_after`, ties in score, accents, unconfirmed transcript
memories in the global folder, files that are not memories.
"""

from __future__ import annotations

import json
import subprocess
from dataclasses import dataclass
from typing import TYPE_CHECKING

from parity import matching_store

if TYPE_CHECKING:
    from pathlib import Path

CLAIMS = [
    "Lifetime probe alpha routes retries through the queue",
    "Lifetime probe beta routes retries through the cache",
    "Garcia café résumé tokens need the Lifetime probe",
    "Cafe resume tokens, Lifetime probe gamma",
]
# end dates around the `forget_after` of every layer (20 store, 25 user, 30 pinned, 45 project, 60 built-in)
ENDS = [3, 0, -1, -19, -20, -21, -24, -25, -26, -29, -30, -31, -44, -45, -46, -59, -60, -61, -400]
GIT = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]


@dataclass(frozen=True)
class Machine:
    home: Path
    project: Path
    store: Path
    children: Path
    env: dict[str, str]


def _git(folder: Path, *args: str) -> None:
    subprocess.run([*GIT, "-C", str(folder), *args], check=True, capture_output=True)


def _repo(folder: Path) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    _git(folder, "init", "-q")
    return folder


def lifetime_probes(folder: Path, seed: int, *, broken: bool = True) -> None:
    """Memories whose end dates and claims make every lifetime and every tie matter."""
    for n, offset in enumerate(ENDS):
        claim = CLAIMS[(n + seed) % len(CLAIMS)]
        fields: dict[str, object] = {"claim": claim, "valid_until": matching_store.day(offset)}
        if n % 3 == 0:
            fields["observed"] = (
                2 + (n + seed) % 3
            )  # ties on score broken by observed, then created
        if n % 4 == 0:
            fields["created"] = matching_store.day(-n)
        matching_store.write_memory(folder, f"probe-{seed}-{n:02}", fields)
    matching_store.write_memory(
        folder, f"probe-{seed}-forgotten", {"claim": CLAIMS[0], "status": "forgotten"}
    )
    matching_store.write_memory(
        folder, f"probe-{seed}-refuted", {"claim": CLAIMS[0], "status": "refuted"}
    )
    if broken:
        (folder / f"probe-{seed}-broken.md").write_text(
            "---\nclaim: [oops\n---\n", encoding="utf-8"
        )
    (folder / "notes.txt").write_text("not a memory", encoding="utf-8")


def _folder(folder: Path, seed: int, *, extra: int, broken: bool = True) -> None:
    matching_store.build(folder, extra=extra)
    lifetime_probes(folder, seed, broken=broken)


def set_remote(repo: Path, url: str, name: str = "origin") -> None:
    _git(repo, "config", f"remote.{name}.url", url)


def submodule(outer: Path) -> Path:
    """A repository at `outer` with a submodule `sub` (added from a local repository); the submodule's folder."""
    source = _repo(outer.parent / f"{outer.name}-source")
    _git(source, "commit", "-q", "--allow-empty", "-m", "x")
    _repo(outer)
    _git(outer, "-c", "protocol.file.allow=always", "submodule", "add", "-q", str(source), "sub")
    return outer / "sub"


def link_folder(
    store: Path, slug: str, remotes: list[str], *, unlinked: str | None = None, seed: int = 9
) -> Path:
    """The store folder of a linked project: its memories and a `link:` mapping in `mem-project.yaml`."""
    folder = store / "projects" / slug
    _folder(folder, seed, extra=7)
    lines = ["link:", f"  remotes: {json.dumps(remotes)}"]
    if unlinked is not None:
        lines.append(f"  unlinked: {unlinked}")
    (folder / "mem-project.yaml").write_text(
        "\n".join(lines) + "\n", encoding="utf-8", newline="\n"
    )
    return folder


def flag(machine: Machine, project: Path, slug: str | None, *, name: str = "flagged") -> None:
    """Set `link` on the registry entry of `project` (added when it has none): this machine's flag."""
    registry = machine.home / "state" / "agent-memory" / "projects.json"
    entries = json.loads(registry.read_text(encoding="utf-8"))
    path = str(project.resolve())
    held = next((n for n, v in entries.items() if v["path"] == path), name)
    entry = entries.setdefault(held, {"path": path, "seen": "2026-12-01"})
    if slug is None:
        entry.pop("link", None)
    else:
        entry["link"] = slug
    registry.write_text(json.dumps(entries), encoding="utf-8")


def _settings(path: Path, days: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"lifetimes:\n  forget_after: {days}\n", encoding="utf-8", newline="\n")


def build(
    root: Path, *, user_settings: bool, global_folder: Path | None = None, broken: bool = True
) -> Machine:
    """The machine under `root`; the global folder is `global_folder` when given (the parity corpus).

    `broken=False` leaves out the unreadable memory file of every folder: a search then has nothing to hand to Python.
    """
    home = root / "home"
    main = _repo(home / "main-repo")
    _git(main, "commit", "-q", "--allow-empty", "-m", "x")
    _folder(main / ".memory", 1, extra=0, broken=broken)
    (home / "ws" / "mid").mkdir(parents=True)
    _git(main, "worktree", "add", "-q", str(home / "ws" / "mid" / "tree"), "-b", "wt")
    top = home / "ws"
    _folder(top / ".memory", 2, extra=20, broken=broken)
    _settings(top / ".memory" / "mem-project.yaml", "none")
    # above the project: `ws` (same name as the top one, so the labels need a longer tail), `tree` (a linked
    # worktree top that maps to `main-repo`), `mid` (no memory folder: passed over), the top `ws`
    inner = home / "ws" / "mid" / "tree" / "ws"
    _folder(inner / ".memory", 3, extra=0, broken=broken)
    project = _repo(inner / "project")
    _folder(project / ".memory", 4, extra=60, broken=broken)
    _settings(project / ".memory" / "mem-project.yaml", 45)
    kids = project / "libs"
    registry: dict[str, dict[str, str]] = {}
    for name in ("kid-b", "kid-a", "no-folder"):
        kid = _repo(kids / name)
        registry[name] = {"path": str(kid), "seen": "2026-12-01"}
        if name != "no-folder":
            _folder(kid / ".memory", 5 + len(name), extra=0, broken=broken)
    registry["outside"] = {"path": str(home / "elsewhere"), "seen": "2026-12-01"}
    registry["itself"] = {"path": str(project), "seen": "2026-12-01"}
    state = home / "state" / "agent-memory"
    state.mkdir(parents=True)
    (state / "projects.json").write_text(json.dumps(registry), encoding="utf-8")
    store = home / "store"
    store.mkdir()
    _settings(store / "mem-store.yaml", 20)
    if global_folder is None:
        _folder(store / "memories", 6, extra=15, broken=broken)
    env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_DATA_HOME": str(home / "share"),
        "MEM_STORE": str(store),
    }
    if global_folder is not None:
        env["MEM_MEMORIES"] = str(global_folder)
    if user_settings:
        _settings(home / "config" / "agent-memory" / "settings.yaml", 25)
    return Machine(home, project, store, kids, env)
