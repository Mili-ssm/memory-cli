"""`mem-corroborate fill`: Python against the Rust binary on equal stores and projects, with a fake `claude` (or
`codex`) as the session. The outcome, the state folder, the store, the project memories, the proposal file and the
recorded session calls are compared. The automatic fill has no command here: `rust/mem/tests/corroborate_fill.rs`."""

from __future__ import annotations

import hashlib
import json
import os
import re
import signal
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from parity import driver_world as dw
from support.executables import WINDOWS
from support.fakes.claude import FakeClaude
from support.fakes.codex import FakeCodex

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

ENTRY = "mem-corroborate"
# written in two halves so that no scanner of this repository reads it as a key
SECRET = "AKIA" + "Q7ZKD2MLPWXR5TNB"
CLAIMS = {
    "projects/alpha/.memory/pin": "Pin the toolchain before a release build.",
    "projects/alpha/.memory/logs": "Read the log before retrying a failed job.",
    "projects/beta/.memory/zebra": "Zebra migration windows differ per region.",
    "gmem/flaky": "A flaky test may hide a real race.",
    "gmem/brief": "State the acceptance check in a brief.",
}


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("fill-install"), (ENTRY,))


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def record(claim: str) -> str:
    return (
        f"---\nkind: lesson\nclaim: {claim}\ncreated: '2026-11-01'\nobserved: 2\nstatus: active\n"
        f"sources:\n- session s1 project aaaaaaaaaaaa\n- session s2 project bbbbbbbbbbbb\n"
        "origin: transcript\nreach: general\nweight: light\n---\nbody\n"
    )


def world(root: Path, impl: str, tools: dw.Install) -> dw.World:
    store = root / "gmem"
    store.mkdir(parents=True)
    (root / "fake").mkdir()
    fake = FakeClaude(root / "fake")
    fake.install()
    env = dw.environment(root, tools, fake) | dw.own_temp(root)
    env |= {
        "MEM_MEMORIES": str(store),
        "MEM_COUNT_TEMP_PROJECTS": "1",
        "PYTHONUTF8": "1",
        "CLAUDE_CODE_EXECPATH": str(fake.binary),
    }
    state = root / "data" / "corroborate"
    return dw.World(root, impl, ENTRY, tools, store, state, fake, env)


def lessons(w: dw.World) -> None:
    for name, claim in CLAIMS.items():
        write(w.root / f"{name}.md", record(claim))
    registry = {p: {"path": str(w.root / "projects" / p)} for p in ("alpha", "beta")}
    write(w.root / "data" / "projects.json", json.dumps(registry))


def unscratched(value: object) -> object:
    """The session's temporary folder has a random name, of its own length in each version."""
    text = json.dumps(value, ensure_ascii=False)
    return json.loads(re.sub(r"mem-corroborate-fill-[A-Za-z0-9_]+", "<SCRATCH>", text))


def unhashed(w: dw.World, state: dict) -> dict:
    """The state tree with what differs by construction made equal: a saved copy is named by a hash of its file's path,
    a journal row holds the hash of a curation log (whose lines are timed) and the log line holds a time and a
    duration."""
    names = {
        hashlib.sha1(str(p).encode()).hexdigest()[:16]: p.relative_to(w.root).as_posix()
        for p in w.root.rglob("*.md")
    }
    found = {}
    for key, value in state.items():
        head, _, name = key.rpartition("/")
        if head.endswith("before"):
            found[f"{head}/{names.get(name, name)}"] = value
        elif name == "journal.jsonl":
            row = r'(\.curation-log", "created": \w+, "hash": )"\w+"'
            found[key] = (*value[:2], re.sub(row, r"\1<log>", value[2]))
        elif key == "log.jsonl":
            timed = re.sub(r'"ms": \d+', '"ms": <ms>', value[2])
            found[key] = (*value[:2], re.sub(r'"t": "[^"]*"', '"t": <t>', timed))
        else:
            found[key] = value
    return found


def seen(w: dw.World, outcome: dw.Outcome) -> dict:
    found = dw.snapshot(w, outcome)
    found["state"] = unhashed(w, found["state"])
    found["calls"] = unscratched(found["calls"])
    out = w.root / "out.json"
    found["out"] = dw.norm(w, out.read_text(encoding="utf-8")) if out.is_file() else None
    return found


def pair(tmp_path: Path, tools: dw.Install, setup: Callable[[dw.World], object]) -> list[dw.World]:
    worlds = [world(tmp_path / impl, impl, tools) for impl in dw.IMPLS]
    for w in worlds:
        setup(w)
    return worlds


def same(worlds: list[dw.World], *args: str, err: bool = True) -> dict:
    """The call on both worlds: equal everything; `<ROOT>` in `args` is the world's folder."""
    shown = []
    for w in worlds:
        done = w.run(*(a.replace("<ROOT>", str(w.root)) for a in args))
        found = seen(w, done)
        if not err:
            code, out, stderr = found["outcome"]
            found["outcome"] = (code, out, bool(stderr))
        shown.append(found)
    assert shown[1] == shown[0], args
    assert worlds[1].native_drivers and not worlds[1].python_drivers
    return shown[0]


def writer(items: object, **more: object) -> dict:
    """A session that writes `items` as its answer."""
    text = json.dumps({"items": items})
    return {"write": {"fill.json": text}, **more}


DRY = ("fill", "--dry-run", "--out", "<ROOT>/out.json")
PROPOSALS = [
    {"id": "p1:logs", "short": "Read the log before a retry.", "topic": "process"},
    {"id": "p1:pin", "short": "Pin the toolchain first. ", "topic": "Release"},
    {"id": "g:flaky", "short": "A flaky test may hide a race: é.", "topic": "testing"},
    {"id": "g:flaky", "short": "Again.", "topic": "testing"},
    {"id": "g:nothing", "short": "Unknown.", "topic": "testing"},
    7,
]


def plan(worlds: list[dw.World], *steps: dict) -> None:
    for w in worlds:
        w.fake.plan(*steps)


def test_nothing_to_fill(tmp_path, tools):
    worlds = pair(tmp_path, tools, lambda _w: None)
    found = same(worlds, *DRY)
    assert found["outcome"][0] == 0 and found["out"] == "[]\n" and not found["calls"]


def test_a_dry_run_then_the_edited_file_applied_and_undone(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    plan(worlds, writer(PROPOSALS))
    found = same(worlds, *DRY, "--budget", "0.5")
    assert found["outcome"][0] == 0 and len(found["calls"]) == 1
    for w in worlds:
        out = w.root / "out.json"
        items = {i["id"]: i for i in json.loads(out.read_text(encoding="utf-8"))}
        logs, flaky, zebra = items["p1:logs"], items["g:flaky"], items["p2:zebra"]
        brief = items["g:brief"] | {"short": "State the check.", "topic": "process"}
        pin = items["p1:pin"] | {"short": f"Use the key {SECRET}.", "topic": "release"}
        zebra |= {"short": "Windows differ per region.", "topic": "data", "load": "index"}
        rows = [
            7,
            {"id": "g:flaky"},
            {"id": "g:none", "short": "x", "topic": "y"},
            logs | {"load": ["yes"]},
            logs | {"load": None},
            logs | {"handle": "other"},
            logs | {"scope": "global"},
            logs | {"short": "a\nb"},
            logs | {"topic": "Two Words Here"},
            logs,
            logs,
            flaky | {"load": "no"},
            brief | {"claim_digest": "0"},
            pin,
            zebra,
        ]
        write(out, json.dumps(rows, ensure_ascii=False))
    applied = same(worlds, "fill", "--items", "<ROOT>/out.json")
    assert applied["outcome"][0] == 1, "the secret is refused by mem"
    assert "3 written, 10 dropped, 2 failed" in applied["outcome"][1]
    stamps = [next((w.state / "runs").iterdir()).name for w in worlds]
    for w, stamp in zip(worlds, stamps, strict=True):
        assert w.run("undo", stamp).code == 0
    assert seen(worlds[1], dw.Outcome(0, "", "")) == seen(worlds[0], dw.Outcome(0, "", ""))


def test_a_claim_changed_after_the_dry_run_is_left(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    plan(worlds, writer(PROPOSALS[:1]))
    same(worlds, *DRY)
    for w in worlds:
        write(w.root / "projects/alpha/.memory/logs.md", record("Read the whole log first."))
    found = same(worlds, "fill", "--items", "<ROOT>/out.json")
    assert "0 written" in found["outcome"][1] and "1 failed" in found["outcome"][1]


@pytest.mark.parametrize(
    "step",
    [
        {"write": {"fill.json": "[1]"}},
        {"write": {"fill.json": "{half"}},
        {},
        {"error": True},
        {"exit": 1},
        {"silent": True},
        {
            "write": {"fill.json": '{"items": []}'},
            "py": "print(json.dumps({'type': 'result', 'is_error': False, 'result': 'done'})); sys.exit(0)",
        },
    ],
    ids=["a-list", "no-json", "no-file", "error", "exit", "silent", "no-cost"],
)
def test_an_odd_session(tmp_path, tools, step):
    worlds = pair(tmp_path, tools, lessons)
    plan(worlds, step)
    assert len(same(worlds, *DRY)["calls"]) == 1


def test_codex_as_the_runner(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    fakes = []
    for w in worlds:
        codex = FakeCodex(w.root / "fake")
        answer = json.dumps({"items": PROPOSALS[:1]})
        codex.plan({"answer": "done", "py": f"open('fill.json', 'w').write({answer!r})"})
        w.env |= {
            "MEM_CODEX": str(codex.binary),
            "FAKE_CODEX_PLAN": str(codex.plan_file),
            "FAKE_CODEX_COUNT": str(codex.count_file),
            "FAKE_CODEX_LOG": str(codex.log_file),
        }
        fakes.append(codex)
    found = same(worlds, *DRY, "--runner", "codex")
    assert found["outcome"][0] == 0 and "tokens (codex)" in found["outcome"][1], found["outcome"]
    calls = [
        [dw.mask_value(w, {"argv": c["argv"], "prompt": c["prompt"]}) for c in f.calls]
        for w, f in zip(worlds, fakes, strict=True)
    ]
    assert len(calls[0]) == 1 and unscratched(calls[1]) == unscratched(calls[0])


@pytest.mark.parametrize(
    "args",
    [
        ("fill",),
        ("fill", "--dry-run"),
        ("fill", "--out", "<ROOT>/out.json"),
        ("fill", "--items", "<ROOT>/x", "--dry-run"),
        ("fill", "--items", "<ROOT>/missing"),
        ("fill", "--items", "<ROOT>/data/projects.json"),
        ("fill", "--dry-run", "--out", "<ROOT>/missing/out.json"),
        ("fill", "--dry-run", "--out", "<ROOT>/repo/out.json"),
        (*DRY, "--claude", ""),
    ],
)
def test_a_refused_form(tmp_path, tools, args):
    def setup(w: dw.World) -> None:
        lessons(w)
        (w.root / "repo" / ".git").mkdir(parents=True)

    found = same(pair(tmp_path, tools, setup), *args)
    assert found["outcome"][0] in {1, 2} and not found["calls"]


def test_a_busy_lock(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    held = []
    for w in worlds:
        write(w.root / "items.json", "[]")
        held.append(jobs.take_run_lock(w.state))
    try:
        found = same(worlds, "fill", "--items", "<ROOT>/items.json")
    finally:
        for lock in held:
            assert lock is not None
            locks.release(lock)
    assert found["outcome"][0] == 1


@pytest.mark.skipif(WINDOWS or (hasattr(os, "geteuid") and os.geteuid() == 0), reason="POSIX modes")
def test_a_mem_that_cannot_write_the_record(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    claim = CLAIMS["projects/alpha/.memory/logs"]
    item = {
        "id": "p1:logs",
        "short": "Read the log first.",
        "topic": "process",
        "claim_digest": hashlib.sha256(claim.encode()).hexdigest(),
    }
    folders = [w.root / "projects/alpha/.memory" for w in worlds]
    for w, folder in zip(worlds, folders, strict=True):
        write(w.root / "items.json", json.dumps([item]))
        folder.chmod(0o500)
    try:
        found = same(worlds, "fill", "--items", "<ROOT>/items.json", err=False)
    finally:
        for folder in folders:
            folder.chmod(0o755)
    assert found["outcome"][0] == 1


@pytest.mark.skipif(WINDOWS, reason="POSIX signals")
def test_an_interrupted_dry_run_writes_nothing(tmp_path, tools):
    worlds = pair(tmp_path, tools, lessons)
    for w in worlds:
        pid = w.root / "pid"
        sleeper = f"open({str(pid)!r}, 'w').write(str(os.getpid())); __import__('time').sleep(60)"
        w.fake.plan({"py": sleeper})

        def session(path: Path = pid) -> int:
            return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0

        done, cleanup = dw.signal_run(
            w, tuple(a.replace("<ROOT>", str(w.root)) for a in DRY), signal.SIGINT, session
        )
        cleanup()
        assert done.code != 0 and done.session_gone
        assert not (w.root / "out.json").exists()
    assert dw.tree(worlds[1], worlds[1].state) == dw.tree(worlds[0], worlds[0].state)
    assert worlds[1].command == [str(tools.binary(ENTRY))] and not worlds[1].python_drivers
