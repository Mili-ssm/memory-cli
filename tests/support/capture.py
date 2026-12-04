"""The capture tests' shared world: a fake `claude`, invented transcripts and a project with one memory.

Here and not in `capture/` because `plugin/test_plugin_shell.py` uses the same `world` fixture (ADR 0041).
A fixture is visible only where its module is imported: import `world` and list it in `__all__`, or take it from
`capture/conftest.py`.
"""

import json
import os
import subprocess
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

import pytest
from memory_cli.capture import state as capture_state
from support.executables import write_fake
from support.launch import mem_run

FAKE = """import json, os, shutil, sys
mode = os.environ.get("FAKE_MODE", "good")
if mode == "never":
    sys.exit("the fake must not be called")
settings = sys.argv[sys.argv.index("--settings") + 1]
with open(os.environ["FAKE_CALLS"], "a") as f:
    f.write(json.dumps({"args": sys.argv[1:], "cwd": os.getcwd(), "files": sorted(os.listdir(".")),
                        "settings": open(settings).read()}) + "\\n")
if os.environ.get("FAKE_COPY_RULES"):
    shutil.copy("rules.txt", os.environ["FAKE_COPY_RULES"])
if os.environ.get("FAKE_DELETE"):
    os.remove(os.environ["FAKE_DELETE"])
if os.environ.get("FAKE_COPY_RECORDED"):
    shutil.copy("recorded.txt", os.environ["FAKE_COPY_RECORDED"])
if mode == "good":
    shutil.copy(os.environ["FAKE_CANDIDATES"], "candidates.json")
elif mode == "badjson":
    open("candidates.json", "w").write("not json")
if mode == "exit1":
    sys.exit(1)
print(json.dumps({"type": "result", "is_error": False, "result": "done", "total_cost_usd": 0.03}))
"""

OWNER = (
    "No, never mock the database in these tests because a mock hid a broken migration last month."
)
GOOD = {
    "kind": "lesson",
    "signal": "owner_correction",
    "reach": "project",
    "weight": "medium",
    "form": "recommendation",
    "claim": "Do not mock the database in this project's tests: a mock hid a broken migration.",
    "context": "when writing tests that touch storage",
    "evidence": "never mock the database in these tests",
    "same_as": None,
}


def entry(kind, content):
    return {"type": kind, "message": {"content": content}}


SPEC = "OAOAOAOAOAAA"


def lines_for(spec, start=0, pad=0):
    """One JSONL line per letter: O is an owner line (`pad` characters longer), A an assistant line."""
    out = []
    for i, kind in enumerate(spec, start):
        if kind == "O":
            out.append(
                entry("user", (OWNER if i == 0 else f"{OWNER} (point {i})") + " x" * (pad // 2))
            )
        else:
            out.append(entry("assistant", [{"type": "text", "text": f"Working on item {i}."}]))
    return "".join(json.dumps(x) + "\n" for x in out)


def build(path, spec):
    path.write_text(lines_for(spec), encoding="utf-8")
    return path


@dataclass
class World:
    """The folders, the fake `claude` and the helpers one test works with."""

    tmp: Path
    fake: Path
    cands: Path
    data: Path
    cdir: Path
    project: Path
    transcript: Path
    calls: Callable[[], list[dict]]


@pytest.fixture
def world(tmp_path, monkeypatch):
    fake = write_fake(tmp_path, "fake-claude", FAKE)
    cands = tmp_path / "cands.json"
    cands.write_text(json.dumps([GOOD]))
    monkeypatch.setenv("FAKE_CALLS", str(tmp_path / "calls"))
    monkeypatch.setenv("FAKE_CANDIDATES", str(cands))
    monkeypatch.setenv("TMPDIR", str(tmp_path / "tmp"))
    monkeypatch.setenv("TEMP", str(tmp_path / "tmp"))  # Windows reads these two, not TMPDIR
    monkeypatch.setenv("TMP", str(tmp_path / "tmp"))
    monkeypatch.setenv("MEM_MEMORIES", str(tmp_path / "gmem"))
    monkeypatch.setenv("HOME", str(tmp_path / "home"))
    monkeypatch.setenv("CLAUDE_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.setenv("MEM_CAPTURE_DELAY", "0")
    (tmp_path / "tmp").mkdir()

    calls_file = tmp_path / "calls"
    w = World(
        tmp=tmp_path,
        fake=fake,
        cands=cands,
        data=Path(os.environ["MEM_DATA"]),
        cdir=capture_state.capture_dir(Path(os.environ["MEM_DATA"])),
        project=tmp_path / "project",
        transcript=tmp_path / "sessions" / "abc.jsonl",
        calls=lambda: (
            [json.loads(x) for x in calls_file.read_text().splitlines()]
            if calls_file.exists()
            else []
        ),
    )
    w.project.mkdir()
    subprocess.run(["git", "init", "-q", str(w.project)], check=True)
    mem(w, "remember", "--kind", "lesson", "--claim", "Always run the validator before a commit.")
    (tmp_path / "sessions").mkdir()
    build(w.transcript, SPEC)
    return w


def mem(w, *args, env=None):
    done = mem_run(
        *args, env={**os.environ, "MEM_PROJECT": str(w.project), **(env or {})}, cwd=w.project
    )
    assert done.returncode == 0, done.stderr
    return done.stdout


def hook(w, cwd=None, transcript=None):
    return json.dumps({
        "transcript_path": str(transcript or w.transcript),
        "cwd": str(cwd or w.project),
    })
