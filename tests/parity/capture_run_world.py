"""The process world of `mem-capture`: a project with one memory, a global memory folder, a transcript and a fake
`claude`, for the parity tests of `run` and of the background commands."""

from __future__ import annotations

import json
import os
import subprocess
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import resources
from parity import driver_world as dw
from support import process_mode
from support.capture import SPEC, lines_for
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from pathlib import Path

ENTRY = "mem-capture"
CLAIM = "Always run the validator before a commit."


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("capture-run-tools"), entries=(ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


class World(dw.World):
    @property
    def project(self) -> Path:
        return self.root / "project"

    @property
    def transcript(self) -> Path:
        return self.root / "sessions" / "abc.jsonl"

    @property
    def out(self) -> Path:
        return self.root / "results" / "deep" / "out.json"

    @property
    def global_folder(self) -> Path:
        return self.root / "gmem"

    def mem(self, *args: str, stdin: str | None = None) -> str:
        env = resources.child_env({**self.env, "MEM_IMPL": "python"})
        done = subprocess.run(
            [*resources.mem_command(), *args],
            env=env,
            cwd=self.project,
            input=stdin,
            capture_output=True,
            text=True,
            check=False,
        )
        assert done.returncode == 0, done.stderr
        return done.stdout

    def argv(self, *extra: str) -> tuple[str, ...]:
        return (
            "run",
            "--transcript",
            str(self.transcript),
            "--out",
            str(self.out),
            "--project",
            str(self.project),
            "--claude",
            str(self.fake.binary),
            *extra,
        )

    def capture(self, *extra: str) -> dw.Outcome:
        return self.run(*self.argv(*extra))


def make(root: Path, impl: str, tools: dw.Install) -> World:
    fake = FakeClaude(root / "fake")
    (root / "home").mkdir(parents=True)
    (root / "tmp").mkdir()
    fake.folder.mkdir()
    fake.install()
    env = dw.environment(root, tools, fake) | {
        "MEM_MEMORIES": str(root / "gmem"),
        "CLAUDE_CONFIG_DIR": str(root / "config"),
        "MEM_PROJECT": str(root / "project"),
        "MEM_COUNT_TEMP_PROJECTS": "1",
        "TMPDIR": str(root / "tmp"),
        "TEMP": str(root / "tmp"),
        "TMP": str(root / "tmp"),
    }
    world = World(root, impl, ENTRY, tools, root / "gmem", root / "data", fake, env)
    world.project.mkdir()
    subprocess.run(["git", "init", "-q", str(world.project)], check=True)
    world.mem("remember", "--kind", "lesson", "--claim", CLAIM)
    world.transcript.parent.mkdir()
    world.transcript.write_text(lines_for(SPEC), encoding="utf-8", newline="\n")
    (world.project / "CLAUDE.md").write_text("Keep it small.\n", encoding="utf-8", newline="\n")
    return world


def session(*candidates: object, raw: str | None = None, delete: str = "", **step: Any) -> dict:
    """The session: keeps a copy of its work folder, then writes `candidates.json`; `delete` is a glob under the
    world's root that it removes, as a memory that goes away between the reading and the writing."""
    py = "shutil.copytree('.', os.environ['FAKE_CLAUDE_LOG'] + '.work', dirs_exist_ok=True)\n"
    if delete:
        py += (
            "import pathlib\n"
            "root = pathlib.Path(os.environ['FAKE_CLAUDE_LOG']).parent.parent\n"
            f"[p.unlink() for p in root.glob({delete!r})]\n"
        )
    text = raw if raw is not None else json.dumps(list(candidates))
    return {"write": {"candidates.json": text}, "py": py, **step}
