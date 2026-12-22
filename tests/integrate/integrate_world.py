"""The world `mem-integrate` tests run in: a store with one synthesis part, a git history, and a fake `claude` that
answers from a queue. Shared, not a `conftest.py`: a second one would replace `tests/conftest.py` for the modules that
import from it."""

from __future__ import annotations

import os
import subprocess
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, NamedTuple

import pytest
from integrate_store import (  # ruff: ignore[unused-import]  (a fixture)
    store_with_part,
)
from memory_cli.core import mem_child, resources
from memory_cli.entry import integrate as entry
from memory_cli.integrate import state as run_state
from parity import driver_world
from support import clock
from support.fakes import claude as claude_fake
from support.launch import inprocess_mem

if TYPE_CHECKING:
    from pathlib import Path

    from integrate_store import Store
    from support.fakes.claude import FakeClaude

LOGS = (".git", ".curation-log", ".integrate-recovery")


DEFAULT_COST = 0.02


def renamed(step: dict) -> dict:
    """A step of `World.answers` as the shared fake reads it (`answer` is its `result`)."""
    return {("result" if key == "answer" else key): value for key, value in step.items()}


def flag_values(argv: list[str], flag: str) -> list[str]:
    start = argv.index(flag) + 1
    stop = next((i for i in range(start, len(argv)) if argv[i].startswith("--")), len(argv))
    return argv[start:stop]


class Outcome(NamedTuple):
    rc: int
    out: str
    err: str


def snapshot(root: Path, ignore: tuple[str, ...] = ()) -> dict[str, bytes]:
    """Every file under `root` by relative path, minus those with a path part that starts with an `ignore`."""
    return {
        p.relative_to(root).as_posix(): p.read_bytes()
        for p in sorted(root.rglob("*"))
        if p.is_file() and not any(part.startswith(ignore) for part in p.relative_to(root).parts)
    }


@dataclass
class World:
    store: Store
    claude: Path
    tmp: Path
    capsys: pytest.CaptureFixture[str]
    fake: FakeClaude = field(init=False)
    work: Path | None = None

    def answers(self, *steps: str | dict) -> None:
        """The session's answers in order: a text, or a step with `answer` (its text), `cost`, `error` or `silent`."""
        plan = [
            {"cost": DEFAULT_COST, **({"result": s} if isinstance(s, str) else renamed(s))}
            for s in steps
        ]
        self.fake.plan(*plan, default={"result": "none", "cost": DEFAULT_COST})

    @property
    def sessions(self) -> list[dict]:
        return [
            {
                "tools": ",".join(flag_values(argv, "--tools")),
                "allowed_tools": flag_values(argv, "--allowedTools"),
                "argv": argv,
            }
            for argv in self.fake.argvs
        ]

    def run(self, *extra: str) -> tuple[int, str]:
        self.capsys.readouterr()
        code = entry.main([
            "run",
            "--store",
            str(self.store.root),
            "--claude",
            str(self.claude),
            *extra,
        ])
        return code, self.capsys.readouterr().out

    def _main(self, *argv: str) -> Outcome:
        self.capsys.readouterr()
        code = entry.main([*argv, "--store", str(self.store.root), "--claude", str(self.claude)])
        captured = self.capsys.readouterr()
        return Outcome(code, captured.out, captured.err)

    def undo(self, run_id: str | None = None) -> Outcome:
        """`mem-integrate --undo RUN` (the latest run by default)."""
        return self._main("--undo", run_id or self.record().run_id)

    def status(self) -> Outcome:
        return self._main("status")

    def mem(self, *argv: str) -> Outcome:
        return Outcome(*self.store.mem(*argv))

    def edit_note(self, slug: str) -> None:
        """An owner edit outside `mem`: the note's text changes, the curation log does not."""
        path = self.store.note_path(slug)
        path.write_text(path.read_text(encoding="utf-8") + "\nAn owner edit.\n", encoding="utf-8")

    def live_text(self) -> str:
        return self.store.write("live.md", "A live addition.\n")

    @property
    def folder(self) -> Path:
        return entry.state_folder(self.store.root)

    def record(self) -> run_state.RunRecord:
        run_id = max(p.name for p in self.folder.iterdir() if p.is_dir())
        found = run_state.read_record(self.folder, run_id)
        assert found is not None
        return found

    def work_file(self, name: str, index: int = 0) -> Path:
        """A session's input file of the latest run, in that run's folder only."""
        return self.folder / self.record().run_id / "work" / str(index) / name

    @property
    def mem_log(self) -> str:
        return (self.folder / self.record().run_id / "log.txt").read_text(encoding="utf-8")

    def row(self, note: str, action: str = "append", handle: str = "alpha") -> str:
        return f"{note} | s:{handle}#basics | {action} | {self.store.fingerprint(handle)}"

    def commits(self) -> list[str]:
        out = subprocess.run(
            ["git", "-C", str(self.store.root), "log", "--format=%s"],
            capture_output=True, text=True, check=False,
        )  # fmt: skip
        return out.stdout.splitlines()

    def attached(self, slug: str) -> bool:
        return self.store.meta(slug).get("part_of") == "alpha#basics"


class ProcessWorld(World):
    """The same store, fake `claude` and checks, but `mem-integrate` runs as a process of its own (through
    `parity/driver_world.py`, started the way the harness routes the entry), so nothing of the test process is
    patched: a test that patches the engine cannot use it."""

    process: driver_world.World

    def _main(self, *argv: str) -> Outcome:
        done = self.process.run(
            *argv, "--store", str(self.store.root), "--claude", str(self.claude)
        )
        return Outcome(done.code, done.out, done.err)

    def run(self, *extra: str) -> tuple[int, str]:
        done = self._main("run", *extra)
        return done.rc, done.out

    def record(self) -> run_state.RunRecord:
        """The latest run. Two runs can share a second, and process ids are not in order on Windows: the folder
        written to last is the later one."""
        latest = max(
            (p for p in self.folder.iterdir() if p.is_dir()),
            key=lambda p: (p.name.rsplit("-", 1)[0], p.stat().st_mtime_ns),
        )
        found = run_state.read_record(self.folder, latest.name)
        assert found is not None
        return found


def _git_world(cls: type[World], store_with_part, tmp_path, capsys, fake) -> World:
    root = store_with_part.root
    git = ["git", "-C", str(root)]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "config", "user.email", "t@example.org"], check=True)
    subprocess.run([*git, "config", "user.name", "t"], check=True)
    result = cls(store_with_part, fake.binary, tmp_path, capsys)
    result.fake = fake
    result.work = entry.state_folder(root)
    return result


@pytest.fixture
def world(store_with_part, tmp_path, monkeypatch, capsys) -> World:
    fake = claude_fake.install(tmp_path, monkeypatch)
    monkeypatch.setattr(mem_child, "mem", inprocess_mem)  # the engine's `mem` calls, run in process
    return _git_world(World, store_with_part, tmp_path, capsys, fake)


@pytest.fixture
def process_world(store_with_part, tmp_path, monkeypatch, capsys) -> ProcessWorld:
    """`world` with the driver in a process of its own and no patch at all."""
    fake = claude_fake.install(tmp_path, monkeypatch)
    result = _git_world(ProcessWorld, store_with_part, tmp_path, capsys, fake)
    assert isinstance(result, ProcessWorld)
    env = clock.child_env(resources.child_env(dict(os.environ)))
    result.process = driver_world.World(
        tmp_path, "mode", "mem-integrate", None, result.store.root, result.folder, fake, env
    )
    return result
