"""Differential test of the Rust record write core against `memories.write.update` (Task 12a1 of the Rust port plan).

The hidden `mem __update [--scope S] FILE < steps.json` applies update steps one by one under the write lock, as a
command does, each step optionally after `log_before`. The same steps run through Python in process on a copy of the
record. Compared: the written record in the canonical tagged form (types and key order: Python writes a changed date
as a quoted string and an untouched one as a date), the frontmatter pieces (BOM, line ending, closing fence), the
body byte for byte, the memory read back, and the `.curation-log` bytes with `t` pinned (`MEM_TEST_CLOCK`).
Bytes of the record are not required to match; the rate is reported (`pytest -s`).
"""

from __future__ import annotations

import datetime
import json
import os
import subprocess
import sys
from dataclasses import dataclass
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import frontmatter
from memory_cli.memories import journal, parse, write
from parity import corpus, yaml_canon
from parity.test_load_records import memory_dict
from support.paths import ENGINE

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

LATER = corpus.LATER
NOW = "1796544000"  # 2026-12-06T08:00:00Z
STAMP = "2026-12-06T08:00:00Z"
ONLY_PYTHON = 3  # the seam's exit for a value Python writes and the port hands back


@dataclass
class Step:
    changes: dict[str, Any]
    log: str | None = None
    today: datetime.date = LATER


def steps_json(steps: list[Step]) -> str:
    return json.dumps([
        {
            "today": step.today.isoformat(),
            "log": step.log,
            "changes": [
                [key, None if value is None else yaml_canon.canonical(value)]
                for key, value in step.changes.items()
            ],
        }
        for step in steps
    ])


def rust_env(state: Path) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env.update(MEM_TEST_CLOCK="1", MEM_TEST_NOW=NOW, MEM_DATA=str(state), MEM_USAGE_LOG="0")
    return env


def run_rust(mem_binary: Path, file: Path, steps: list[Step], state: Path):
    return subprocess.run(
        [str(mem_binary), "__update", str(file)],
        input=steps_json(steps).encode(),
        capture_output=True,
        env=rust_env(state),
        check=False,
        timeout=60,
    )


def run_python(file: Path, steps: list[Step]) -> dict[str, Any] | Exception:
    """The last memory the steps give, as the loader tests compare it, or the exception Python raised."""
    memory = parse._parse(file, "global")
    try:
        for step in steps:
            if step.log:
                journal.log_before(memory, step.log)
            memory = write.update(memory, step.today, **step.changes)
    except Exception as exc:  # ruff: ignore[blind-except] - the test compares what Python refuses
        return exc
    return memory_dict(memory)


def written(path: Path) -> tuple[Any, ...]:
    """The record in the canonical tagged form, with the pieces `join` keeps."""
    parts = frontmatter.split(path.read_bytes().decode("utf-8"))
    assert parts is not None, path
    return (
        yaml_canon.load(parts.head, "safe"),
        parts.body,
        parts.bom,
        parts.eol,
        parts.close,
    )


def copies(source: Path, tmp_path: Path) -> tuple[Path, Path]:
    pair = []
    for side in ("py", "rs"):
        folder = tmp_path / side
        folder.mkdir()
        pair.append(folder / source.name)
        pair[-1].write_bytes(source.read_bytes())
    return pair[0], pair[1]


def compare(mem_binary, source: Path, steps: list[Step], tmp_path: Path) -> str:
    """ "" when the two agree and "deferred" when only Python writes it; the first difference raises."""
    py_file, rs_file = copies(source, tmp_path)
    state = tmp_path / "state"
    expected = run_python(py_file, steps)
    done = run_rust(mem_binary, rs_file, steps, state)
    if isinstance(expected, Exception):
        assert done.returncode == 1, (source.name, expected, done.stderr.decode())
        assert (
            rs_file.read_bytes() == source.read_bytes()
            or py_file.read_bytes() != source.read_bytes()
        )
        return ""
    if done.returncode == ONLY_PYTHON:
        return "deferred"
    assert done.returncode == 0, (source.name, done.stderr.decode())
    assert written(rs_file) == written(py_file), (
        f"{source.name}\n{rs_file.read_text()}\n{py_file.read_text()}"
    )
    rust_memory = json.loads(done.stdout)[0]
    rust_memory["error"] = rust_memory["error"] and rust_memory["error"].split(":")[0]
    python_memory = {**expected, "error": expected["error"] and expected["error"].split(":")[0]}
    assert rust_memory == python_memory, source.name
    log = ".curation-log"
    py_log, rs_log = py_file.parent / log, rs_file.parent / log
    assert rs_log.exists() == py_log.exists(), source.name
    if py_log.exists():
        assert rs_log.read_bytes() == py_log.read_bytes(), source.name
        assert STAMP in py_log.read_text(encoding="utf-8")
    return "bytes" if rs_file.read_bytes() == py_file.read_bytes() else "types"


@pytest.fixture(scope="module")
def memories(tmp_path_factory) -> list[Path]:
    root = tmp_path_factory.mktemp("update-store") / "store"
    corpus.build(root)
    return sorted((root / corpus.MEMORIES).glob("*.md"))


# What the owner types into `mem remember`: values a YAML emitter must quote, keep or fold.
TRICKY_CLAIMS = [
    "Tabs\there and  inner  spaces",
    "  leading and trailing spaces  ",
    "Numeric looking 1e3",
    "0x10",
    "1e3",
    "yes",
    "null",
    "~",
    "2026-12-01",
    "12:30:45",
    "Colon: inside and a # hash",
    "# starts with a hash",
    "[a, b] looks like a flow list",
    "{a: b} looks like a flow map",
    "- looks like a list item",
    "Emoji \U0001f600 and accents \u00e9\u00f1",
    "It's a 'quoted' and \"double\" claim",
    "Percent % and at @ and backtick `",
    "A very long claim " + "word " * 60,
    "Carriage\rreturn in the middle",
]
TRICKY_CONTEXTS = [
    "line one\nline two",
    "crlf\r\nline",
    "tabs\tand: colons # and hashes",
    "  padded  ",
    "[x, y]",
    "\U0001f600 emoji context",
    "context " + "long " * 80,
]


def cli_env(root: Path) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env.update(
        PYTHONPATH=str(ENGINE),
        PYTHONUTF8="1",
        HOME=str(root / "home"),
        MEM_DATA=str(root / "data"),
        MEM_STORE=str(root / "store"),
        MEM_SANDBOX="1",
        MEM_TEST_CLOCK="1",
        MEM_TODAY="2026-12-05",
        MEM_USAGE_LOG="0",
    )
    return env


def cli_runner(root: Path, env: dict[str, str]):
    def mem(*args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, "-m", "memory_cli", *args],
            capture_output=True,
            text=True,
            env=env,
            check=False,
            timeout=120,
            cwd=root,
        )

    return mem


def rewrite(mem, handle: str, index: int) -> None:
    """The commands that change a record after `remember`: an observation, a confirmation, an edit."""
    mem("observe", "--global", handle)
    note = TRICKY_CONTEXTS[index % len(TRICKY_CONTEXTS)].replace("\n", " ")
    mem("confirm", "--global", handle, "--source", f"session s{index}", "--note", note)
    if index % 3 == 0:
        mem("memory", "edit", "--global", handle, "--claim", f"Edited: {TRICKY_CLAIMS[index]}")
    if index % 4 == 0:
        mem("memory", "edit", "--global", handle, "--context", TRICKY_CONTEXTS[-1 - index % 3])


@pytest.fixture(scope="module")
def cli_memories(tmp_path_factory) -> list[Path]:
    """Records the Python CLI wrote and rewrote (`remember`, `confirm --note`, `observe`, `memory edit`), the way an
    agent's commands leave them, as opposed to the corpus the `memories.write` functions build."""
    root = tmp_path_factory.mktemp("cli-store")
    env = cli_env(root)
    (root / "home").mkdir()
    mem = cli_runner(root, env)
    assert mem("init", str(root / "store")).returncode == 0
    handles = []
    for index, claim in enumerate(TRICKY_CLAIMS):
        context = (
            ["--context", TRICKY_CONTEXTS[index % len(TRICKY_CONTEXTS)]] if index % 2 == 0 else []
        )
        done = mem("remember", "--global", "--kind", "lesson", "--claim", claim, *context)
        if done.returncode == 0:
            handles.append(done.stdout.split("\t")[0])
    assert len(handles) >= len(TRICKY_CLAIMS) // 2, "the CLI refused most of the claims"
    env["MEM_TODAY"] = "2026-12-06"
    for index, handle in enumerate(handles):
        rewrite(mem, handle, index)
    files = sorted((root / "store" / corpus.MEMORIES).glob("*.md"))
    assert len(files) == len(handles)
    return files


def test_records_the_cli_wrote_take_the_update_sequences_alike(
    mem_binary, cli_memories, tmp_path, capsys
):
    outcome: dict[str, int] = {"bytes": 0, "types": 0, "deferred": 0, "": 0}
    for index, source in enumerate(cli_memories):
        memory = parse._parse(source, "global")
        for name, steps in shapes(memory).items():
            case = tmp_path / f"{index}-{name}"
            case.mkdir()
            outcome[compare(mem_binary, source, steps, case)] += 1
    compared = outcome["bytes"] + outcome["types"]
    with capsys.disabled():
        print(
            f"\nupdate parity (CLI-written records): {len(cli_memories)} records, {compared} writes compared, "
            f"record bytes equal {outcome['bytes']}/{compared}, deferred {outcome['deferred']}, "
            f"refused by both {outcome['']}"
        )
    assert compared > 8 * len(cli_memories) // 2
    assert outcome["deferred"] == 0


@pytest.fixture(autouse=True)
def pinned_clock(monkeypatch):
    monkeypatch.setenv("MEM_TEST_CLOCK", "1")
    monkeypatch.setenv("MEM_TEST_NOW", NOW)


def shapes(memory) -> dict[str, list[Step]]:
    """The update sequences the commands make, from the engine's own call sites."""
    n = memory.observed + 1
    return {
        "observe": [Step({"observed": n, "last_observed": LATER})],
        "manual-end": [
            Step({"valid_until": datetime.date(2027, 3, 1), "valid_until_set": "manual"})
        ],
        "refute": [
            Step({"status": "refuted", "refuted": LATER, "superseded_by": "plain-lesson-memory"})
        ],
        "short": [Step({"short": "A fresh short form", "short_by": "model"})],
        "short-versions": [  # the same day replaces its version, an earlier day sorts before the later ones
            Step({"short": "First short form"}),
            Step({"short": "Second short form"}),
            Step({"short": "Earlier short form"}, today=datetime.date(2026, 12, 4)),
        ],
        "new-keys": [
            Step({
                "log": ["2026-12-06 s1 worked"],
                "distinct_from": ["a", "b"],
                "context": "line one\nline two\n",
                "triage_reason": "señal ✓ 😀 'q' \"d\" yes: no # x",
                "reach": "general",
                "reviewed": LATER,
            })
        ],
        "removals": [Step({"valid_until": None, "context": None, "sources": None})],
        "body": [Step({"body": "New body ✓\r\nline 2\n"})],
        "confirm-observe": [
            Step({"owner_confirmed": LATER}, log="confirm"),
            Step({"observed": n, "last_observed": LATER, "valid_until": datetime.date(2027, 6, 1)}),
            Step({"valid_until_set": "manual", "valid_until": None}),
        ],
    }


def test_every_corpus_record_takes_the_update_sequences_alike(
    mem_binary, memories, tmp_path, capsys
):
    outcome: dict[str, int] = {"bytes": 0, "types": 0, "deferred": 0, "": 0}
    applied: dict[str, int] = {}
    for index, source in enumerate(memories):
        memory = parse._parse(source, "global")
        for name, steps in shapes(memory).items():
            case = tmp_path / f"{index}-{name}"
            case.mkdir()
            result = compare(mem_binary, source, steps, case)
            outcome[result] += 1
            if result in {"bytes", "types"}:
                applied[source.name] = applied.get(source.name, 0) + 1
    compared = outcome["bytes"] + outcome["types"]
    with capsys.disabled():
        print(
            f"\nupdate parity: {compared} writes compared, record bytes equal {outcome['bytes']}/{compared}, "
            f"deferred {outcome['deferred']}, refused by both {outcome['']}"
        )
    assert (
        applied["edge-crlf.md"]
        and applied["edge-bom.md"]
        and applied["edge-no-trailing-newline.md"]
    )
    assert compared > 8 * len(memories) // 2
    assert outcome["deferred"] == 0


@pytest.mark.parametrize(
    "text",
    [
        "no frontmatter\n",
        "---\nkind: [\n---\nbody\n",
        "---\n- a\n- b\n---\nbody\n",
        "---\nkind: lesson\nclaim: Never closed\n",
        "---\n---\nbody\n",
    ],
)
def test_a_file_python_refuses_is_refused_and_left_alone(mem_binary, tmp_path, text):
    source = tmp_path / "m.md"
    source.write_bytes(text.encode())
    steps = [Step({"observed": 2})]
    assert isinstance(run_python(tmp_path / "m.md", steps), Exception)
    assert source.read_bytes() == text.encode()
    done = run_rust(mem_binary, source, steps, tmp_path / "state")
    assert done.returncode == 1, done.stderr.decode()
    assert source.read_bytes() == text.encode()
    assert not (tmp_path / ".curation-log").exists()


def test_a_datetime_in_the_record_is_handed_back_before_any_side_effect(mem_binary, tmp_path):
    text = "---\nkind: lesson\nclaim: X\nstamp: 2026-12-01 10:00:00\n---\nbody\n"
    source = tmp_path / "m.md"
    source.write_bytes(text.encode())
    done = run_rust(mem_binary, source, [Step({"observed": 2}, log="confirm")], tmp_path / "state")
    assert done.returncode == ONLY_PYTHON, done.stderr.decode()
    assert source.read_bytes() == text.encode()
    assert not (tmp_path / ".curation-log").exists()
