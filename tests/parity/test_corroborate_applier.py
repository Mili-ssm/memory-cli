"""The Applier of the corroboration pass, Python's side of `corroborate_applier.golden.json`: the same initial files and
groups give these files, curation logs, journal rows and counts, and the undo of the run puts the initial files back.
`corroborate_applier_failing.golden.json` is the same for a `mem` that does its work and then exits 1 (POSIX).
`rust/mem/tests/corroborate_applier.rs` holds the Rust Applier to the same file, with the real `mem` of each side.

`UPDATE_GOLDEN=1` writes the files."""

from __future__ import annotations

import json
import os
import re
import shlex
from pathlib import Path

import pytest
from memory_cli.corroborate import decide, run, state
from memory_cli.corroborate.run import Applier
from memory_cli.memories import records
from support.executables import WINDOWS

pytestmark = pytest.mark.slow

GOLDEN = Path(__file__).with_name("corroborate_applier.golden.json")
FAILING_GOLDEN = Path(__file__).with_name("corroborate_applier_failing.golden.json")
TODAY = "2026-12-18"
# written in two halves so that no scanner of this repository reads it as a key
SECRET = "AKIA" + "Q7ZKD2MLPWXR5TNB"
KEY_A, KEY_B = "aaaaaaaaaaaa", "bbbbbbbbbbbb"


def record(claim: str, *sources: str, created: str = "2026-11-01") -> str:
    lines = "".join(f"- {s}\n" for s in sources)
    return (
        f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: {len(sources)}\n"
        f"status: active\nsources:\n{lines}origin: transcript\nreach: general\nweight: light\n---\nbody\n"
    )


INITIAL = {
    "p1/.memory/keep.md": record("Pin the toolchain before a release build.", "session s1"),
    "p1/.memory/drop.md": record(
        "Pin the toolchain version before building a release.", "session s2", created="2026-11-02"
    ),
    "p1/.memory/member.md": record("Read the log before retrying a failed job.", "session s3"),
    "p2/.memory/one.md": record("Zebra migration windows differ per region.", "session s4"),
    "p2/.memory/two.md": record(
        "Zebra migration windows differ for each region.", "session s5", created="2026-11-03"
    ),
    "gmem/flaky.md": record("A flaky test may hide a real race.", f"session g1 project {KEY_A}"),
    "gmem/flaky-again.md": record(
        "A test that is flaky may hide a real race.",
        f"session g2 project {KEY_B}",
        created="2026-11-04",
    ),
    "gmem/brief.md": record(
        "State the acceptance check in a brief.", f"session g3 project {KEY_A}"
    ),
}
# id -> (folder, handle)
LESSONS = {
    "p1:keep": ("p1/.memory", "keep"),
    "p1:drop": ("p1/.memory", "drop"),
    "p1:member": ("p1/.memory", "member"),
    "p2:one": ("p2/.memory", "one"),
    "p2:two": ("p2/.memory", "two"),
    "g:flaky": ("gmem", "flaky"),
    "g:flaky-again": ("gmem", "flaky-again"),
}
ENTRY_1, ENTRY_2 = f"session s1 project {KEY_A}", f"session s2 project {KEY_B}"
ENTRY_7 = f"session s7 project {KEY_B}"


def write_global(claim: str, entries: list[str], cases: list[str]) -> dict:
    return {
        "kind": "write_global",
        "claim": claim,
        "context": "when a job failed",
        "record_kind": "lesson",
        "weight": "medium",
        "entries": entries,
        "cases": cases,
    }


GROUPS = [
    {"ids": ["p1:keep", "p1:drop"], "actions": [
        {"kind": "merge", "keep": "p1:keep", "drop": "p1:drop", "project": "p1"}]},
    {"ids": ["g:flaky", "g:flaky-again"], "actions": [
        {"kind": "merge_global", "keep": "g:flaky", "drop": "g:flaky-again"}]},
    {"ids": ["p1:member"], "actions": [
        write_global(
            "Reading the log before a retry may show why the job failed.",
            [ENTRY_1, ENTRY_2],
            ["2026-11-05 session s1 worked", "2026-11-06 session s2 failed", "2026-11-07 session s9 worked"],
        ),
        {"kind": "link", "member": "p1:member", "project": "p1"},
    ]},
    {"ids": ["g:brief"], "actions": [
        {"kind": "sighting", "target": "brief", "entry": ENTRY_7,
         "cases": ["2026-11-08 session s7 worked", "2026-11-09 session s7 failed"]},
        {"kind": "cases", "target": "brief", "entry": f"session g3 project {KEY_A}",
         "cases": ["2026-11-10 session g3 worked"]},
        {"kind": "sighting", "target": "brief", "entry": ENTRY_7, "cases": []},
    ]},
    {"ids": ["g:brief", "p2:one"], "actions": [
        write_global("State the acceptance check in a brief.", [f"session s8 project {KEY_A}"], []),
    ]},
    {"ids": ["p2:one"], "actions": [
        write_global(f"The deploy key is {SECRET}.", [ENTRY_1], []),
        {"kind": "link", "member": "p2:one", "project": "p2"},
    ]},
    {"ids": ["p2:one", "p2:two"], "actions": [
        {"kind": "merge", "keep": "p2:one", "drop": "p2:two", "project": "p2"},
        {"kind": "sighting", "target": "no-such-record", "entry": ENTRY_7, "cases": []},
        {"kind": "link", "member": "p2:one", "project": "p2", "target": "brief"},
    ]},
]  # fmt: skip
# one action of each step, for a `mem` that changes its files and then exits 1
FAILING = [
    GROUPS[0],
    {"ids": ["p2:one"], "actions": [write_global("A retry may hide the cause.", [ENTRY_1], [])]},
    {"ids": ["g:flaky"], "actions": [
        {"kind": "sighting", "target": "brief", "entry": ENTRY_7,
         "cases": ["2026-11-08 session s7 worked"]}]},
    {"ids": ["g:flaky-again"], "actions": [
        {"kind": "cases", "target": "flaky", "entry": f"session g1 project {KEY_A}",
         "cases": ["2026-11-10 session g1 worked"]}]},
    {"ids": ["p1:member"], "actions": [
        {"kind": "link", "member": "p1:member", "project": "p1", "target": "brief"}]},
]  # fmt: skip


def environment(root: Path) -> dict[str, str]:
    return {
        "HOME": str(root / "home"),
        "MEM_DATA": str(root / "data"),
        "MEM_MEMORIES": str(root / "gmem"),
        "XDG_CONFIG_HOME": str(root / "cfg"),
        "XDG_DATA_HOME": str(root / "share"),
        "MEM_TODAY": TODAY,
        "MEM_TEST_CLOCK": "1",
    }


def files(root: Path) -> dict[str, str]:
    """Every file of the memory folders, with the clock of the curation log and the root masked."""
    out = {}
    for top in ("gmem", "p1", "p2"):
        for path in sorted((root / top).rglob("*")):
            if path.is_file() and not path.name.endswith(".lock"):
                text = path.read_text(encoding="utf-8").replace(str(root), "<R>")
                out[path.relative_to(root).as_posix()] = re.sub(r'"t": "[^"]*"', '"t": "<T>"', text)
    return out


def rows(root: Path, journal: Path) -> list[dict]:
    out = []
    for line in journal.read_text(encoding="utf-8").splitlines():
        row = json.loads(line)
        row["file"] = Path(row["file"]).relative_to(root).as_posix()
        if row["file"].endswith(".curation-log") and row["hash"]:
            row["hash"] = "<H>"  # the log holds the clock
        out.append(row)
    return out


def lessons(root: Path) -> dict:
    out = {}
    for key, (folder, handle) in LESSONS.items():
        scope = "global" if folder == "gmem" else "project"
        found = {m.handle: m for m in records.load_memories(root / folder, scope)}
        project = None if scope == "global" else root / folder.split("/")[0]
        out[key] = decide.Lesson(key, scope, project, found[handle])
    return out


def apply(root: Path, groups: list[dict]) -> dict:
    folder = root / "data" / "corroborate" / "runs" / "one"
    folder.mkdir(parents=True, mode=0o700)
    applier = Applier(state.Journal(folder), lessons(root), root / "gmem", root, lambda _line: None)
    applied = []
    for row in groups:
        applier.current = decide.Group(row["ids"], "", "")
        actions = [
            decide.Action(**a | ({"project": root / a["project"]} if "project" in a else {}))
            for a in row["actions"]
        ]
        applied.append(applier.apply(applier.current, actions))
    result = {
        "applied": applied,
        "counts": applier.counts,
        "refused_ids": sorted(applier.refused_ids),
        "files": files(root),
        "journal": rows(root, folder / "journal.jsonl"),
    }
    done, message = state.undo_run(folder)
    assert done, message
    result["after_undo"] = files(root)
    return result


def failing_mem(root: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """The Applier's `mem` runs the real one and then exits 1."""
    wrapper = root / "mem-fails"
    wrapper.write_text(f'#!/bin/sh\n{shlex.join(run.MEM)} "$@"\nexit 1\n', encoding="utf-8")
    wrapper.chmod(0o755)
    monkeypatch.setattr(run, "MEM", [str(wrapper)])


@pytest.mark.parametrize(
    ("groups", "golden", "fails"),
    [
        (GROUPS, GOLDEN, False),
        pytest.param(
            FAILING,
            FAILING_GOLDEN,
            True,
            marks=pytest.mark.skipif(WINDOWS, reason="the failing `mem` is a shell script"),
        ),
    ],
    ids=["whole", "fails-after-writing"],
)
def test_the_applier_and_the_undo_of_its_run_give_the_golden(
    tmp_path, monkeypatch, groups, golden, fails
):
    root = tmp_path.resolve()
    for name, value in environment(root).items():
        monkeypatch.setenv(name, value)
    for name in ("MEM_STORE", "MEM_PROJECT"):
        monkeypatch.delenv(name, raising=False)
    for name, text in INITIAL.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")
    if fails:
        failing_mem(root, monkeypatch)
    got = {"initial": INITIAL, "lessons": LESSONS, "groups": groups, **apply(root, groups)}
    text = json.dumps(got, indent=1, sort_keys=True).replace(SECRET, "<SECRET>") + "\n"
    if os.environ.get("UPDATE_GOLDEN"):
        golden.write_text(text, encoding="utf-8", newline="\n")
    assert json.loads(text) == json.loads(golden.read_text(encoding="utf-8"))
