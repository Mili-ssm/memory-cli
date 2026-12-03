"""A project with children: home/ws holds a local child `app`, a grandchild `core`, a linked child `svc` and a
child `ghost` whose link cannot be reached. Everything lives under the test's HOME (parents and children only
walk folders under it)."""

import datetime
import os
import subprocess
from pathlib import Path

from memory_cli.memories import locations, project_links

TODAY = datetime.date.today()
MODIFIED = datetime.datetime(2026, 12, 1, 12, tzinfo=datetime.UTC)
REMOTE = "github.com/acme/svc"


def put(folder: Path, handle: str, claim: str, *, ended_days_ago: int | None = None) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    end = (
        f"valid_until: {(TODAY - datetime.timedelta(days=ended_days_ago)).isoformat()}\n"
        if ended_days_ago is not None
        else ""
    )
    path = folder / f"{handle}.md"
    path.write_text(
        f"---\nkind: lesson\nclaim: {claim}\ncreated: 2026-11-01\nobserved: 1\nstatus: active\n{end}---\n",
        encoding="utf-8",
    )
    os.utime(path, (MODIFIED.timestamp(), MODIFIED.timestamp()))
    return path


class World:
    def __init__(self, tmp_path: Path, *, ghost: bool = False) -> None:
        self.home = tmp_path / "home"
        self.ws = self.home / "ws"
        self.app = self.ws / "app"
        self.core = self.app / "libs" / "core"
        self.svc = self.ws / "svc"
        self.store = tmp_path / "store"
        self.data = tmp_path / "data"
        put(self.ws / ".memory", "own", "The workspace rule about retries.")
        put(self.app / ".memory", "app-live", "Kiln retries in the app need jitter.")
        put(self.app / ".memory", "app-live-2", "Glaze batches in the app need labels.")
        put(self.app / ".memory", "app-cold", "Old kiln retries note.", ended_days_ago=10)
        put(self.app / ".memory", "app-gone", "Ancient kiln retries note.", ended_days_ago=100)
        put(self.core / ".memory", "core-live", "Kiln retries in core are idempotent.")
        self._link_svc()
        paths = [self.app, self.core, self.svc]
        if ghost:
            self.ghost = self.ws / "ghost"
            self.ghost.mkdir()
            paths.append(self.ghost)
        for path in paths:
            locations.register_project(self.data, path, TODAY)
        env = {"MEM_DATA": str(self.data), "HOME": str(self.home)}
        locations.set_registry_link(env, self.svc, "svc")
        if ghost:
            locations.set_registry_link(env, self.ghost, "ghost")

    def _link_svc(self) -> None:
        (self.store).mkdir()
        (self.store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
        folder = self.store / "projects" / "svc"
        folder.mkdir(parents=True)
        project_links.write_link(folder, project_links.Link("svc", folder, (REMOTE,), (), None))
        put(folder, "svc-live", "Kiln retries in the service need backoff.")
        self.svc.mkdir(parents=True)
        for args in (["init", "-q"], ["remote", "add", "origin", f"https://{REMOTE}.git"]):
            subprocess.run(["git", "-C", str(self.svc), *args], check=True, capture_output=True)

    def activate(self, monkeypatch) -> None:
        monkeypatch.setenv("HOME", str(self.home))
        monkeypatch.setenv("MEM_DATA", str(self.data))
        monkeypatch.setenv("MEM_STORE", str(self.store))
        monkeypatch.setenv("MEM_MEMORIES", str(self.home.parent / "gmem"))
        monkeypatch.setenv("MEM_PROJECT", str(self.ws))
        monkeypatch.chdir(self.ws)
        locations.forget_resolution()
