"""What only the `mem-research` run tests need on top of `parity/driver_world.py`: a store with knowledge notes (so a
search finds something), the fake `claude` steps of the memory session, and a snapshot of the run folders that masks
what differs between two worlds on purpose: the hash of the store path in the state folder's name, and the
seconds a session took."""

from __future__ import annotations

import hashlib
import json
import re
import subprocess
from pathlib import Path
from typing import Any

from memory_cli.core import resources
from parity import driver_world as dw
from support.fakes.claude import FakeClaude

ENTRY = "mem-research"
QUESTION = "How does attention replace recurrence?"
HASH = re.compile(r"(research[\\/])[0-9a-f]{12}")
WALL = re.compile(r'"wall": [0-9.]+')
NOTE = """---
claim: Attention can replace recurrence in sequence models
topics: [{topic}]
confidence: low
level: basic
origin: experience
updated: 2026-11-26
---

## Claim

Attention can replace recurrence in sequence models.

## Evidence

x

## Applies when

x

## Does not apply when

x
"""


class World(dw.World):
    def ask(
        self, *args: str, question: str | None = QUESTION, env: dict[str, str] | None = None
    ) -> dw.Outcome:
        """`mem-research` for this world's store and fake `claude`, the question first (None: no question)."""
        given = [] if question is None else [question]
        return self.run(
            *given,
            *args,
            "--store",
            str(self.store),
            "--claude",
            str(self.fake.binary),
            env=env,
        )

    @property
    def runs(self) -> Path:
        """The folder of this store's runs (the hash is Python's: `sha1` of the resolved store path)."""
        key = hashlib.sha1(str(self.store.resolve()).encode()).hexdigest()[:12]
        return self.state / "research" / key / "runs"

    def run_folders(self) -> list[Path]:
        return sorted(self.runs.glob("*")) if self.runs.exists() else []

    def status(self) -> dict:
        (folder,) = self.run_folders()
        return json.loads((folder / "status.json").read_text(encoding="utf-8"))


def need(
    answer: str = "It does (alpha).",
    covers: bool = True,
    more: list | None = None,
    contrast: list | None = None,
    **step: object,
) -> dict:
    """A memory session that writes a good `need.json` into its folder."""
    data = {
        "answer": answer,
        "covers": covers,
        "more_searches": more or [],
        "contrast": contrast or [],
    }
    return {"write": {"need.json": json.dumps(data)}, "result": "ok", **step}


def make(root: Path, impl: str, tools: dw.Install, with_notes: bool = True) -> World:
    """A store (`mem init`) with two knowledge notes and a fake `claude`."""
    store, home = root / "store", root / "home"
    home.mkdir(parents=True)
    fake = FakeClaude(root / "fake")
    fake.folder.mkdir()
    fake.install()
    env = dw.environment(root, tools, fake)
    child = resources.child_env({**env, "MEM_IMPL": "python"})
    done = subprocess.run(
        [*resources.mem_command(), "init", str(store)],
        env={**child, "MEM_STORE": str(store)},
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stderr
    for topic in ("attention", "recurrence") if with_notes else ():
        folder = store / "knowledge" / topic
        folder.mkdir(parents=True)
        (folder / f"{topic}-note.md").write_text(
            NOTE.format(topic=topic), encoding="utf-8", newline="\n"
        )
    return World(root, impl, ENTRY, tools, store, Path(env["MEM_DATA"]), fake, env)


def both(tmp_path: Path, tools: dw.Install) -> tuple[World, World]:
    return tuple(  # pyright: ignore[reportReturnType]
        make(tmp_path / impl, impl, tools) for impl in dw.IMPLS
    )


def unhash(value: Any) -> Any:
    """`value` with the hash of the store path in a state folder's name, and the seconds a session took, masked."""
    if isinstance(value, str):
        return WALL.sub('"wall": <t>', HASH.sub(r"\1<H>", value))
    if isinstance(value, list | tuple):
        return type(value)(unhash(each) for each in value)
    if isinstance(value, dict):
        return {unhash(key): unhash(each) for key, each in value.items()}
    return value


def snapshot(world: World, outcome: dw.Outcome | None = None) -> dict:
    """`driver_world.snapshot` with the store's git objects left out (there are none) and the two masks of `unhash`."""
    shown = dw.snapshot(world, outcome)
    shown["state"] = {
        name: entry for name, entry in shown["state"].items() if name.startswith("research")
    }
    return unhash(shown)
