"""What only the `mem-synthesize` topic tests need on top of `parity/driver_world.py`: a store with notes and history,
the fake `claude` steps of the writer, the checker and the fixer, and a snapshot that leaves out the git objects
(their ids hold the clock) and the commit ids a log line prints."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

from memory_cli.core import resources
from parity import driver_world as dw
from support.fakes.claude import FakeClaude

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
COMMIT_ID = re.compile(r"(exit \d+ )[0-9a-f]{7,40}")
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

    def history(self) -> list[str]:
        done = subprocess.run(
            ["git", "log", "--format=%s"],
            cwd=self.store,
            capture_output=True,
            text=True,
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
        f"    open(os.path.join(store, 'syntheses', topic + '.md'), 'w').write({text!r}.replace('TOPIC', topic))\n"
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
        "    open(path, 'w').write(text)\n"
    )
    return {"py": py, "result": answer, **step}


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
    """`driver_world.snapshot` without the git objects of the store and with the commit ids of log lines masked."""
    shown = dw.snapshot(world, outcome)
    shown["store"] = {
        name: entry
        for name, entry in shown["store"].items()
        if name != ".git" and not name.startswith(".git/")
    }
    shown["state"] = {
        name: (kind, mode, COMMIT_ID.sub(r"\1<ID>", text) if text else text)
        for name, (kind, mode, text) in shown["state"].items()
        if name.startswith("synthesize-")
    }
    shown["history"] = world.history()
    return shown
