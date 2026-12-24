"""Parity of `mem-corroborate digest`: both versions run on equal stores with a fake `claude` (or `codex`), and the
outcome, the data folder (digest file, state of tries), the sheet and the session calls are compared."""

from __future__ import annotations

import datetime
import json
import os
import re
import signal
import subprocess
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.memories import records
from parity import driver_world as dw
from support.executables import WINDOWS
from support.fakes.claude import FakeClaude
from support.fakes.codex import FakeCodex

if TYPE_CHECKING:
    from collections.abc import Sequence

ENTRY = "mem-corroborate"
DAY = "2026-12-18"
TODAY = datetime.date.fromisoformat(DAY)
TOPIC = "briefing"
LESSONS = [
    (
        "Give a subagent the check that tells it the task is done, as it may help.",
        "When briefing a subagent, giving it the acceptance check first may help.",
    ),
    (
        "Name the files a subagent may touch, which may keep it from widening its scope.",
        "When briefing a subagent, naming the files it may touch may help.",
    ),
    (
        "Ask a subagent for a report of a fixed length, which may keep the finding visible.",
        "When briefing a subagent, asking for a report of a fixed length may help.",
    ),
]
HEADING = "when briefing a subagent"
LINES = [
    "giving it the acceptance check first may let it tell when it is done",
    "naming the files it may touch may keep it from widening its scope",
    "asking for a report of a fixed length may keep the one finding visible",
]
SCRATCH = re.compile(r"mem-corroborate-digest-[A-Za-z0-9_]{8}")


class World(dw.World):
    """`store` is the folder of the global memories, `state` the data folder."""

    codex: FakeCodex
    claude: str | None = None
    """What `--claude` gets; None is the fake."""

    def run(self, *args: str, env: dict[str, str] | None = None) -> dw.Outcome:
        extra = {"MEM_IMPL": "python"} if self.impl == "py" else {}
        claude = str(self.fake.binary) if self.claude is None else self.claude
        command = [*self.command, "digest", *args, "--claude", claude]
        self.commands.append(command)
        done = subprocess.run(
            command,
            env={**self.env, **extra, **(env or {})},
            capture_output=True,
            encoding="utf-8",
            check=False,
            timeout=dw.TIMEOUT,
            cwd=self.root,
        )
        return dw.Outcome(done.returncode, done.stdout, done.stderr)

    @property
    def digest_file(self) -> Path:
        return self.state / "rules-digest.json"

    @property
    def tries_file(self) -> Path:
        return self.state / "corroborate" / "digest-attempts.json"

    def lessons(self) -> list:
        found = records.load_memories(self.store, "global")
        by_claim = {m.claim: m for m in found}
        return [by_claim[claim] for claim, _short in LESSONS if claim in by_claim]

    def ids(self) -> list[str]:
        return [f"g:{m.handle}" for m in self.lessons()]


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("digest-install"), (ENTRY,))


def make(root: Path, impl: str, tools: dw.Install, *, seeded: bool = True) -> World:
    for name in ("home", "gmem", "tmp", "data"):
        (root / name).mkdir(parents=True)
    fake = FakeClaude(root / "fake")
    fake.folder.mkdir()
    fake.install()
    codex = FakeCodex(fake.folder)
    env = {
        **dw.environment(root, tools, fake),
        "MEM_MEMORIES": str(root / "gmem"),
        **dw.own_temp(root),
        "PYTHONUTF8": "1",
        "MEM_TEST_CLOCK": "1",
        "MEM_TODAY": DAY,
        "MEM_CODEX": str(codex.binary),
        "FAKE_CODEX_PLAN": str(codex.plan_file),
        "FAKE_CODEX_COUNT": str(codex.count_file),
        "FAKE_CODEX_LOG": str(codex.log_file),
    }
    world = World(root, impl, ENTRY, tools, root / "gmem", root / "data", fake, env)
    world.codex = codex
    for claim, short in LESSONS if seeded else []:
        made = records.write_memory(
            world.store,
            "global",
            kind="lesson",
            claim=claim,
            body="b\n",
            today=TODAY,
            origin="transcript",
            reach="general",
            weight="light",
            topic=TOPIC,
            sources=[
                f"session s{n} project {records.project_key(Path(project))}"
                for n, project in ((5, "/pa"), (6, "/pb"))
            ],
        )
        records.update(made, TODAY, short=short, short_by="model", triage=None)
    return world


@pytest.fixture
def worlds(tmp_path: Path, tools: dw.Install) -> list[World]:
    return [make(tmp_path / impl, impl, tools) for impl in dw.IMPLS]


def session(world: World, name: str, text: str | None, **step: object) -> dict:
    """A session that keeps what it was asked (`asked-<name>`, appended) and writes `text` to its answer file."""
    kept = str(world.root / f"asked-{name}")
    py = f"open({kept!r}, 'ab').write(open('input.txt', 'rb').read() + b'\\n=====\\n')\n"
    files = {} if text is None else {f"digest-{name}.json": text}
    return {"py": py, "write": files, **step}


def writer(world: World, heading: str | None = HEADING, lines: Sequence[str] = LINES) -> dict:
    topic = {
        "topic": TOPIC,
        "lines": [
            {"id": ident, "line": line} for ident, line in zip(world.ids(), lines, strict=False)
        ],
    }
    if heading is not None:
        topic["heading"] = heading
    return session(world, "write", json.dumps({"topics": [topic]}))


def checker(world: World, unfaithful: Sequence[int] = (), judged: int = 3) -> dict:
    verdicts = [
        {
            "id": ident,
            "reason": "the checker's | reason,\nin two lines: señal",
            "fits": True,
            "faithful": n not in unfaithful,
        }
        for n, ident in enumerate(world.ids()[:judged])
    ]
    return session(world, "check", json.dumps({"verdicts": verdicts}))


def shown(world: World, outcome: dw.Outcome) -> dict:
    found = dw.snapshot(world, outcome)
    asked = {
        name: (world.root / f"asked-{name}").read_text(encoding="utf-8")
        for name in ("write", "check")
        if (world.root / f"asked-{name}").exists()
    }
    sheet = world.root / "sheet.md"
    found["asked"] = asked
    found["sheet"] = sheet.read_bytes() if sheet.is_file() else None
    found["left"] = sorted(SCRATCH.sub("<SCRATCH>", p.name) for p in (world.root / "tmp").iterdir())
    found["codex"] = [(call["argv"], call["prompt"]) for call in world.codex.calls]
    text = json.dumps(found, default=lambda data: data.decode("utf-8"), sort_keys=True)
    text = dw.mask_paths(text, str(world.state), str(world.root))
    return json.loads(SCRATCH.sub("mem-corroborate-digest-<R>", text))


def same(worlds: list[World], *args: str, env: dict[str, str] | None = None) -> dict:
    """Runs both with `args`, proves the Rust one ran natively, compares everything and returns the result."""
    python, rust = worlds
    ran = [(each, each.run(*args, env=env)) for each in worlds]
    assert rust.native_drivers and not rust.python_drivers
    assert shown(python, ran[0][1]) == shown(rust, ran[1][1])
    return json.loads(ran[1][1].out) if ran[1][1].out else {"code": ran[1][1].code}


def plan(worlds: list[World], *steps) -> None:
    """Each step is a function of the world; the calls made so far keep their place."""
    for world in worlds:
        made = len(world.fake.calls)
        world.fake.plan(*[{}] * made, *[step(world) for step in steps])


def test_no_lessons_means_nothing_to_do(tmp_path: Path, tools: dw.Install) -> None:
    worlds = [make(tmp_path / impl, impl, tools, seeded=False) for impl in dw.IMPLS]
    result = same(worlds)
    assert result["topics"] == 0 and result["stopped"] is None


def test_a_first_digest_then_one_changed_lesson_then_a_prune(worlds: list[World]) -> None:
    plan(worlds, writer, checker)
    sheet = "--sheet"
    first = same(worlds, sheet, "sheet.md")
    assert (first["headings_written"], first["lines_written"], first["cost"]) == (1, 3, 0.06)
    assert same(worlds)["topics"] == 0
    for world in worlds:
        records.update(
            world.lessons()[1], TODAY, short="When briefing a subagent, stating the check may help."
        )
    new = ["unused", "stating the first check may let it tell when it is done"]
    plan(
        worlds,
        lambda w: session(
            w,
            "write",
            json.dumps({
                "topics": [{"topic": TOPIC, "lines": [{"id": w.ids()[1], "line": new[1]}]}]
            }),
        ),
        checker,
    )
    assert same(worlds, sheet, "sheet.md")["lines_written"] == 1
    for world in worlds:
        data = json.loads(world.digest_file.read_text(encoding="utf-8"))
        data["topics"]["gone"] = {"heading": "when gone", "of": "x", "lines": {}}
        world.digest_file.write_text(json.dumps(data), encoding="utf-8", newline="\n")
        tries = {"tries": {"h:gone@x": 1}, "failures": {"count": 0, "fingerprint": None}}
        world.tries_file.write_text(json.dumps(tries), encoding="utf-8", newline="\n")
    same(worlds, "--dry-run")
    assert "gone" in worlds[1].digest_file.read_text(encoding="utf-8")
    same(worlds)
    assert "gone" not in worlds[1].digest_file.read_text(encoding="utf-8")
    assert "gone" not in worlds[1].tries_file.read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("heading", "lines", "unfaithful", "judged"),
    [
        ("h" * 81, LINES, (), 3),
        ("when briefing.", LINES, (), 3),
        (HEADING, ["x" * 121, LINES[1], LINES[2]], (), 3),
        (HEADING, ["two\nlines", LINES[1]], (1,), 3),
        (None, LINES, (), 3),
        (HEADING, LINES, (0,), 1),
    ],
    ids=["long-heading", "period", "long-line", "newline", "no-heading", "left-out"],
)
def test_refusals_by_the_code_and_the_checker(
    worlds: list[World], heading, lines, unfaithful, judged
) -> None:
    plan(
        worlds,
        lambda w: writer(w, heading, lines),
        lambda w: checker(w, unfaithful, judged),
    )
    same(worlds, "--sheet", "sheet.md")


def test_a_dry_run_writes_the_sheet_and_nothing_else(worlds: list[World]) -> None:
    plan(worlds, writer, lambda w: checker(w, (2,)))
    result = same(worlds, "--dry-run", "--sheet", "sheet.md")
    assert result["lines_written"] == 0 and not worlds[1].digest_file.exists()
    assert (worlds[1].root / "sheet.md").is_file() and not worlds[1].tries_file.exists()


def test_the_tries_of_a_refused_line_are_used_up(worlds: list[World]) -> None:

    def refuse(world: World) -> dict:
        return checker(world, (0,))

    plan(worlds, writer, refuse)
    assert same(worlds)["refused_check"] == 1
    plan(worlds, lambda w: writer(w, None), refuse)
    assert same(worlds)["refused_check"] == 1
    assert same(worlds)["topics"] == 0


@pytest.mark.parametrize("who", ["writer", "checker"])
@pytest.mark.parametrize(
    "answer",
    [
        {"text": "this is not json"},
        {"text": "[]"},
        {"text": None},
        {"text": "{}", "exit": 1},
        {"text": "{}", "error": True},
        {"text": "{}", "silent": True},
        {"text": "{}", "cost": None},
    ],
    ids=["no-json", "list", "no-file", "exit", "error", "silent", "no-cost"],
)
def test_an_odd_session_writes_no_digest(worlds: list[World], who: str, answer: dict) -> None:
    def odd(name: str):
        rest = {k: v for k, v in answer.items() if k != "text"}
        return lambda w: session(w, name, answer["text"], **rest)

    plan(worlds, *([odd("write")] if who == "writer" else [writer, odd("check")]))
    result = same(worlds)
    assert result["stopped"] and not worlds[1].digest_file.exists()


def test_three_failures_wait_for_the_lessons_to_change(worlds: list[World]) -> None:
    for _ in range(3):
        plan(worlds, lambda w: session(w, "write", "no"))
        same(worlds)
    assert "waiting" in same(worlds)["stopped"]
    for world in worlds:
        records.update(world.lessons()[1], TODAY, claim="A changed claim may be asked again.")
    asked = len(worlds[1].fake.calls)
    plan(worlds, writer, checker)
    assert same(worlds)["stopped"] is None
    assert len(worlds[1].fake.calls) == asked + 2


def test_a_digest_file_that_cannot_be_read_starts_no_session(worlds: list[World]) -> None:
    rust = worlds[1]
    rust.digest_file.mkdir(parents=True)
    outcome = rust.run()
    assert outcome.code == 1 and "rules-digest.json" in json.loads(outcome.out)["stopped"]
    assert not rust.fake.calls and not rust.tries_file.exists()


def test_a_tries_file_that_cannot_be_read_starts_no_session(worlds: list[World]) -> None:
    rust = worlds[1]
    rust.tries_file.mkdir(parents=True)
    outcome = rust.run()
    assert outcome.code == 1 and "digest-attempts.json" in json.loads(outcome.out)["stopped"]
    assert not rust.fake.calls and not rust.digest_file.exists()


def test_an_unwritable_sheet_does_not_fail_an_applied_run(worlds: list[World]) -> None:
    plan(worlds, writer, checker)
    result = same(worlds, "--sheet", "no-such-folder/sheet.md")
    assert result["headings_written"] == 1 and "sheet" in result["stopped"]


def test_a_sheet_inside_a_repository_is_refused(worlds: list[World]) -> None:
    for world in worlds:
        (world.root / "repo" / ".git").mkdir(parents=True)
    ran = [each.run("--sheet", "repo/sheet.md") for each in worlds]
    assert ran[0].code == ran[1].code == 2
    assert all("repository" in outcome.err and not outcome.out for outcome in ran)
    assert not any(each.fake.calls for each in worlds)


def test_a_busy_lock(worlds: list[World]) -> None:
    held = [jobs.take_run_lock(each.state / "corroborate") for each in worlds]
    try:
        assert same(worlds)["stopped"] == "a run is going"
    finally:
        for lock in held:
            assert lock is not None
            locks.release(lock)


def test_an_invalid_runner_setting_fails_the_step(worlds: list[World]) -> None:
    rust = worlds[1]
    outcome = rust.run(env={"MEM_RUNNER": "other"})
    stopped = json.loads(outcome.out)["stopped"]
    assert outcome.code == 1 and stopped.startswith("the step failed: ") and "MEM_RUNNER" in stopped
    assert rust.native_drivers and not rust.fake.calls


def test_no_claude_binary(worlds: list[World]) -> None:
    for world in worlds:
        world.claude = ""
    assert same(worlds)["stopped"] == "no claude binary"


def test_a_digest_file_only_python_reads_is_refused_untouched(worlds: list[World]) -> None:
    rust = worlds[1]
    rust.digest_file.write_text('{"topics": NaN}', encoding="utf-8", newline="\n")
    outcome = rust.run()
    assert outcome.code == 1 and "remove it" in json.loads(outcome.out)["stopped"]
    assert rust.digest_file.read_text(encoding="utf-8") == '{"topics": NaN}'
    assert not rust.fake.calls and not rust.tries_file.exists()


@pytest.mark.parametrize("missing", [False, True], ids=["answers", "no-binary"])
def test_codex_as_the_runner(worlds: list[World], missing: bool) -> None:
    for world in worlds:
        steps = []
        for step, name in ((writer(world), "write"), (checker(world), "check")):
            text = step["write"][f"digest-{name}.json"]
            py = f"open('digest-{name}.json', 'w', encoding='utf-8').write({text!r})"
            steps.append({"py": py, "answer": "done"})
        world.codex.plan(*steps)
    env = {"PATH": "", "HOME": "/nonexistent", "MEM_CODEX": "/nonexistent"} if missing else None
    result = same(worlds, "--runner", "codex", env=env)
    assert bool(result["stopped"]) == missing


@pytest.mark.skipif(WINDOWS, reason="signals to a child are POSIX")
def test_an_interrupt_writes_nothing(worlds: list[World]) -> None:
    ends = []
    for world in worlds:
        pid_file = world.root / "session.pid"
        py = f"import time\nopen({str(pid_file)!r}, 'w').write(str(os.getpid()))\ntime.sleep(60)"
        world.fake.plan({"py": py})

        def session_pid(path: Path = pid_file) -> int:
            return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0

        ended, cleanup = dw.signal_run(
            world, ("digest", "--claude", str(world.fake.binary)), signal.SIGINT, session_pid
        )
        try:
            assert ended.session_gone
            ends.append((
                ended.code in {-signal.SIGINT, 128 + signal.SIGINT},
                dw.tree(world, world.state),
                os.listdir(world.root / "tmp"),
            ))
        finally:
            cleanup()
    assert ends[0] == ends[1] and ends[1][0] and not ends[1][2]
