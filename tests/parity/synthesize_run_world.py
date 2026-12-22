"""What only the `mem-synthesize` topic tests need on top of `parity/driver_world.py`: a store with notes and history,
the fake `claude` steps of the writer, the checker and the fixer, and a snapshot that leaves out the git objects
(their ids hold the clock) and the commit ids a log line prints."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

from memory_cli.core import resources
from parity import driver_world as dw
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

ENTRY = "mem-synthesize"
NOTE = """---
claim: A note about {topic}
topics: [{topic}]
confidence: low
level: basic
origin: experience
updated: 2026-11-26
---

## Claim

x

## Evidence

x

## Applies when

x

## Does not apply when

x
"""
SYNTHESIS = """---
title: TOPIC
topics: [notes]
created: '2026-12-18'
updated: '2026-12-18'
---

## Summary

Summary.

## Alpha

Alpha text one. Second sentence here.

Sources: experience 2026-11-17

## Beta

Beta text one. Beta second sentence.

Sources: experience 2026-11-17
"""
DONE_LIST = "backfill-done.json"
GROUP = re.compile(r'"group": "[0-9a-f]{32}"')  # the random id a `mem` call gives its undo group
COMMIT_ID = re.compile(r"(exit \d+ )[0-9a-f]{7,40}")
WALL = re.compile(r"\bwall=[0-9.]+s")  # the time a session took, in the run's log
OK_REPORT = "COUNTS: checked=2 unsupported=0\n"
ONE_CLAIM = (
    "alpha | Second sentence here | unsupported | n | Cut.\nCOUNTS: checked=2 unsupported=1\n"
)


class World(dw.World):
    def start(self, *args: str, env: dict[str, str] | None = None) -> dw.Outcome:
        """`mem-synthesize` for this world's store and fake `claude`; without `--no-references` unless asked."""
        given = args if "--references" in args else (*args, "--no-references")
        return self.run(
            *(a for a in given if a != "--references"),
            "--store",
            str(self.store),
            "--claude",
            str(self.fake.binary),
            env=env,
        )

    def backfill(self, *args: str, env: dict[str, str] | None = None) -> dw.Outcome:
        """`mem-synthesize --backfill ARGS` for this world's store and fake `claude`."""
        return self.run(
            "--backfill",
            *args,
            "--store",
            str(self.store),
            "--claude",
            str(self.fake.binary),
            env=env,
        )

    def history(self) -> list[str]:
        return self._git("log", "--format=%s")

    def last_commit_files(self) -> list[str]:
        return self._git("show", "--name-only", "--format=", "HEAD")

    def _git(self, *args: str) -> list[str]:
        done = subprocess.run(
            ["git", *args],
            cwd=self.store,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=True,
        )
        return done.stdout.splitlines()


def writer(
    *,
    answer: object = "done",
    synthesis: bool = True,
    extra: str = "",
    text: str = SYNTHESIS,
    **step: object,
) -> dict:
    """The writer session: writes `syntheses/<topic>.md` (the topic is in its prompt) and answers `answer`."""
    py = (
        "import re\n"
        "topic = re.search(r'^Topic: (.+)$', argv[argv.index('-p') + 1], re.M).group(1)\n"
        "store = os.environ['MEM_STORE']\n"
        f"if {synthesis!r}:\n"
        f"    open(os.path.join(store, 'syntheses', topic + '.md'), 'w', newline='\\n').write({text!r}.replace('TOPIC', topic))\n"
        f"{extra}"
    )
    return {"py": py, "result": answer, **step}


def checker(report: str = OK_REPORT, name: str = "report-1.md", **step: object) -> dict:
    return {"write": {name: report}, "result": "checked", **step}


def fixer(
    *, also_beta: bool = False, answer: str = "alpha: Second sentence here", **step: object
) -> dict:
    """A fixer that cuts the alpha sentence, and with `also_beta` rewrites the beta part too."""
    py = (
        "store = os.environ['MEM_STORE']\n"
        "for name in os.listdir(os.path.join(store, 'syntheses')):\n"
        "    path = os.path.join(store, 'syntheses', name)\n"
        "    text = open(path).read().replace('Second sentence here.', 'Cut.')\n"
        f"    if {also_beta!r}:\n"
        "        text = text.replace('Beta text one.', 'Beta CHANGED.')\n"
        "    open(path, 'w', newline='\\n').write(text)\n"
    )
    return {"py": py, "result": answer, **step}


README = """# Knowledge: notes

Reusable conclusions about notes.

<!-- hub:index:start -->
### general

| Claim | Confidence | Level | Topics |
| --- | --- | --- | --- |
| [A note about notes](n0.md) | low | basic | notes |
<!-- hub:index:end -->
"""
SOURCED = SYNTHESIS.replace(
    "Sources: experience 2026-11-17", "Sources: [n0](../knowledge/notes/n0.md)"
)
TARGET = "../knowledge/notes/n0.md"
NOTE_FOR_WRITER = (
    "d = os.path.join(store, 'knowledge', 'notes')\n"
    "os.makedirs(d, exist_ok=True)\n"
    f"open(os.path.join(d, 'n0.md'), 'w', newline='\\n').write({NOTE.format(topic='notes')!r})\n"
    f"open(os.path.join(d, 'README.md'), 'w', newline='\\n').write({README!r})\n"
)


def references(
    answer: object = f"alpha | 1 | {TARGET}\nbeta | 1 | {TARGET}", **step: object
) -> dict:
    """The reference session: reads nothing, answers `alpha | 1 | <path>` lines."""
    return {"result": answer, **step}


def seed(world: World, *handles: str, text: str = SOURCED) -> None:
    """Syntheses with notes as sources, committed so that the run's history shows only what the run changes."""
    folder = world.store / "syntheses"
    folder.mkdir(exist_ok=True)
    notes = world.store / "knowledge" / "notes"
    notes.mkdir(parents=True, exist_ok=True)
    (notes / "n0.md").write_text(NOTE.format(topic="notes"), encoding="utf-8", newline="\n")
    (notes / "README.md").write_text(README, encoding="utf-8", newline="\n")
    for handle in handles:
        (folder / f"{handle}.md").write_text(
            text.replace("TOPIC", handle), encoding="utf-8", newline="\n"
        )


def make(root: Path, impl: str, tools: dw.Install, notes: dict[str, int] | None = None) -> World:
    """A store (`mem init`, history) with `notes` (topic: how many) and a fake `claude`."""
    store, home = root / "store", root / "home"
    home.mkdir(parents=True)
    fake = FakeClaude(root / "fake")
    fake.folder.mkdir()
    fake.install()
    env = dw.environment(root, tools, fake)
    child = resources.child_env({**env, "MEM_IMPL": "python"})
    for args in (["init", str(store)], ["history", "init"]):
        done = subprocess.run(
            [*resources.mem_command(), *args],
            env={**child, "MEM_STORE": str(store)},
            cwd=store if args[0] == "history" else root,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        assert done.returncode == 0, done.stderr
    for topic, count in (notes or {}).items():
        folder = store / "knowledge" / topic
        folder.mkdir(parents=True)
        for n in range(count):
            (folder / f"n{n}.md").write_text(
                NOTE.format(topic=topic), encoding="utf-8", newline="\n"
            )
    return World(root, impl, ENTRY, tools, store, Path(env["MEM_DATA"]), fake, env)


def both(
    tmp_path: Path, tools: dw.Install, notes: dict[str, int] | None = None
) -> tuple[World, World]:
    return tuple(  # pyright: ignore[reportReturnType]
        make(tmp_path / impl, impl, tools, notes) for impl in dw.IMPLS
    )


def snapshot(world: World, outcome: dw.Outcome | None = None) -> dict:
    """`driver_world.snapshot` without the git objects of the store and with the commit ids and the session times of
    log lines masked."""
    shown = dw.snapshot(world, outcome)
    shown["store"] = {
        name: (kind, mode, GROUP.sub('"group": "<ID>"', text) if text else text)
        for name, (kind, mode, text) in shown["store"].items()
        if name != ".git" and not name.startswith(".git/")
    }
    shown["state"] = {
        name: (kind, mode, WALL.sub("wall=<S>", COMMIT_ID.sub(r"\1<ID>", text)) if text else text)
        for name, (kind, mode, text) in shown["state"].items()
        if name.startswith(("synthesize-", "backfill-")) or name == DONE_LIST
    }
    shown["history"] = world.history()
    return shown


class Pair(NamedTuple):
    py: World
    rs: World
    py_out: dw.Outcome
    rs_out: dw.Outcome
    shown: dict


def assert_same(py_snap: dict, rs_snap: dict, same_err: bool) -> None:
    """Every part of the two snapshots is equal; with `same_err` false (a crash: Python prints a traceback, Rust one
    line) the outcome is compared without its stderr."""
    if not same_err:
        py_snap, rs_snap = ({**each, "outcome": each["outcome"][:2]} for each in (py_snap, rs_snap))
    for part, py_part in py_snap.items():
        rs_part = rs_snap[part]
        if isinstance(py_part, dict):
            for name in sorted(py_part.keys() | rs_part.keys()):
                assert py_part.get(name) == rs_part.get(name), f"{part}: {name}"
        assert py_part == rs_part, (part, py_part, rs_part)


def assert_answered_by_rust(py: World, rs: World) -> None:
    """The Rust binary answered the Rust world and no Python driver ran in it, while the Python world did start its
    Python driver: the log of Python starts works, so an empty one in the Rust world means no hand-over."""
    assert py.python_drivers, "the log of Python starts shows no Python driver in the Python world"
    assert rs.native_drivers and not rs.deferred_to_python
    if rs.fake.calls:  # a session of the fake `claude` is a logged Python start: the full proof
        assert dw.ran_natively(rs)


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    steps: Sequence[dict] = (),
    default: dict | None = None,
    notes: dict[str, int] | None = None,
    setup: Callable[[World], None] | None = None,
    env: dict[str, str] | Callable[[World], dict[str, str]] | None = None,
    same_err: bool = True,
) -> Pair:
    """One run on two identical worlds; the whole snapshot of each must be equal, and the Rust side must have been
    answered by the binary, no Python driver."""
    py, rs = both(tmp_path, tools, notes)
    outs = []
    for each in (py, rs):
        if setup is not None:
            setup(each)
        each.fake.plan(*steps, default=default)
        outs.append(each.start(*args, env=env(each) if callable(env) else env))
    py_snap, rs_snap = snapshot(py, outs[0]), snapshot(rs, outs[1])
    assert_same(py_snap, rs_snap, same_err)
    assert_answered_by_rust(py, rs)
    return Pair(py, rs, outs[0], outs[1], rs_snap)
