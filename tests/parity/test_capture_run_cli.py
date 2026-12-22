"""Differential test of the Rust `mem-capture run` against the Python entry.

Each case builds two equal worlds (a project with one memory, a global memory folder, a transcript and a fake
`claude`), calls Python's entry on one and the Rust binary of an install on the other, and compares the exit code,
both streams, the result file, the memory folders, the work folder the session saw and the calls the fake recorded.
Each native case proves that the binary answered and no Python driver did. The state files of the background capture
(`capture/state.py`) have no command yet: the golden files the Rust unit tests read and write are checked here
against what Python writes."""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess
import time
from datetime import UTC, datetime
from pathlib import Path
from types import SimpleNamespace
from typing import TYPE_CHECKING, Any, NamedTuple

import pytest
from memory_cli.capture import state as capture_state
from memory_cli.core import resources
from parity import driver_world as dw
from support import process_mode
from support.capture import GOOD, OWNER, SPEC, lines_for
from support.executables import WINDOWS
from support.fakes.claude import FakeClaude

if TYPE_CHECKING:
    from collections.abc import Callable

pytestmark = pytest.mark.slow

ENTRY = "mem-capture"
CLAIM = "Always run the validator before a commit."
GLOBAL_CLAIM = "A review by a second agent found defects that tests had not shown."
PARAPHRASE = {
    **GOOD,
    "claim": "Prefer a real database over a mock when testing storage code here.",
    "evidence": "the owner asked us to stop mocking the database",
}
TEMP_WORK = re.compile(r"mem-capture-[A-Za-z0-9_]+")
PROJECT_KEY = re.compile(r"project [0-9a-f]{12}")
GOLDEN = Path(__file__).parents[2] / "rust/mem-core/tests/golden/capture/state"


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


def add_global(world: World) -> str:
    """A global transcript record: one `mem` wrote in the project, moved to the global folder."""
    before = set((world.project / ".memory").glob("*.md"))
    world.mem(
        "remember",
        "--kind=lesson",
        f"--claim={GLOBAL_CLAIM}",
        "--origin",
        "transcript",
        "--reach",
        "general",
        "--weight",
        "light",
        "--source=session earlier",
    )
    (made,) = set((world.project / ".memory").glob("*.md")) - before
    world.global_folder.mkdir(exist_ok=True)
    shutil.move(made, world.global_folder / made.name)
    return made.stem


def project_handle(world: World) -> str:
    (made,) = (world.project / ".memory").glob("*.md")
    return made.stem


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


def shown(world: World, outcome: dw.Outcome) -> dict:
    def mask(text: str) -> str:
        return PROJECT_KEY.sub("project <KEY>", TEMP_WORK.sub("mem-capture-<T>", text))

    def folder(path: Path) -> dict:
        return {
            name: mask(str(entry))
            for name, entry in dw.tree(world, path).items()
            if not name.endswith(".lock")
        }

    calls = json.loads(mask(json.dumps(dw.calls(world))))
    return {
        "outcome": (
            outcome.code,
            mask(dw.norm(world, outcome.out)),
            mask(dw.norm(world, outcome.err)),
        ),
        "result": mask(dw.masked(world, world.out.read_bytes())) if world.out.is_file() else None,
        "project": folder(world.project / ".memory"),
        "global": folder(world.global_folder),
        "seen": folder(Path(str(world.fake.log_file) + ".work")),
        "calls": calls,
        "left": sorted((world.root / "tmp").glob("mem-capture-*")) != [],
    }


class Pair(NamedTuple):
    py: World
    rs: World
    out: dw.Outcome
    result: dict[str, Any] | None


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *extra: str,
    steps: Callable[[World], list[dict]] | None = None,
    setup: Callable[[World], object] | None = None,
    start: Callable[[World], dw.Outcome] | None = None,
    same_err: bool = True,
) -> Pair:
    """One run on two identical worlds, everything compared; the Rust side answered by the binary."""
    worlds = [make(tmp_path / impl, impl, tools) for impl in dw.IMPLS]
    snaps, outs = [], []
    for each in worlds:
        if setup is not None:
            setup(each)
        each.fake.plan(*(steps(each) if steps else [session(GOOD)]))
        outcome = start(each) if start else each.capture(*extra)
        outs.append(outcome)
        snaps.append(shown(each, outcome))
    py, rs = worlds
    if not same_err:
        for snap in snaps:
            snap["outcome"] = snap["outcome"][:2]
    for part, expected in snaps[0].items():
        assert snaps[1][part] == expected, part
    assert py.python_drivers and rs.native_drivers and not rs.deferred_to_python
    result = json.loads(rs.out.read_text(encoding="utf-8")) if rs.out.is_file() else None
    return Pair(py, rs, outs[1], result)


def outcomes(pair: Pair) -> list[tuple[str, str | None]]:
    assert pair.result is not None
    return [(row["outcome"], row["reason"]) for row in pair.result["written"]]


def test_a_window_is_read_and_its_candidates_kept(tmp_path: Path, tools: dw.Install) -> None:
    pair = compare(
        tmp_path,
        tools,
        "--model",
        "sonnet",
        "--budget",
        "0.5",
        steps=lambda _: [session(GOOD, PARAPHRASE)],
    )
    assert pair.out.code == 0 and pair.result is not None
    assert len(pair.result["candidates"]) == len(pair.result["dropped"]) == 1
    assert dw.ran_natively(pair.rs)


@pytest.mark.parametrize("linked", ["new", "project", "global"])
def test_write_applies_the_candidate(tmp_path: Path, tools: dw.Install, linked: str) -> None:
    def candidate(world: World) -> dict:
        match linked:
            case "project":
                return {**GOOD, "claim": CLAIM, "same_as": f"m:{project_handle(world)}"}
            case "global":
                (path,) = world.global_folder.glob("*.md")
                return {**GOOD, "claim": GLOBAL_CLAIM, "same_as": f"g:{path.stem}"}
            case _:
                return GOOD

    pair = compare(
        tmp_path,
        tools,
        "--write",
        setup=add_global if linked == "global" else None,
        steps=lambda world: [session(candidate(world))],
    )
    wanted = "remembered" if linked == "new" else "sighting"
    assert outcomes(pair) == [(wanted, None)]


@pytest.mark.parametrize("case", ["temporary", "project gone", "global gone", "nul"])
def test_a_candidate_skipped_before_mem_is_called(  # ruff: ignore[complex-structure] - one branch per case
    tmp_path: Path, tools: dw.Install, case: str
) -> None:
    reasons = {
        "temporary": "a temporary project",
        "project gone": "not a memory of this project any more",
        "global gone": "not a global memory any more",
        "nul": "could not be applied",
    }

    def setup(world: World) -> None:
        if case in {"temporary", "global gone"}:
            add_global(world)
        if case == "temporary":
            del world.env["MEM_COUNT_TEMP_PROJECTS"]
            world.env |= dict.fromkeys(("TMPDIR", "TEMP", "TMP"), str(world.root))

    def steps(world: World) -> list[dict]:
        item = dict(GOOD)
        gone = ""
        if case in {"temporary", "global gone"}:
            (path,) = world.global_folder.glob("*.md")
            item |= {"claim": GLOBAL_CLAIM, "same_as": f"g:{path.stem}"}
            gone = "gmem/*.md" if case == "global gone" else ""
        elif case == "project gone":
            item |= {"claim": CLAIM, "same_as": f"m:{project_handle(world)}"}
            gone = "project/.memory/*.md"
        else:
            item["claim"] = GOOD["claim"] + "\x00 tail"
        return [session(item, delete=gone)]

    pair = compare(tmp_path, tools, "--write", setup=setup, steps=steps)
    assert outcomes(pair) == [("skipped", reasons[case])]


@pytest.mark.parametrize("own_day", [None, "2024-03-05"], ids=["tomorrow", "older"])
def test_the_day_passed_to_mem_is_the_transcripts_never_past_today(
    tmp_path: Path, tools: dw.Install, own_day: str | None
) -> None:
    def setup(world: World) -> None:
        at = (
            time.time() + 86_400
            if own_day is None
            else datetime.fromisoformat(f"{own_day}T12:00:00+00:00").timestamp()
        )
        os.utime(world.transcript, (at, at))

    pair = compare(tmp_path, tools, "--write", setup=setup)
    assert outcomes(pair) == [("remembered", None)]
    day = own_day or datetime.now(UTC).date().isoformat()  # the world runs with TZ=UTC
    (record,) = [
        path.read_text(encoding="utf-8")
        for path in (pair.rs.project / ".memory").glob("*.md")
        if "session abc" in path.read_text(encoding="utf-8")
    ]
    assert f"- {day} session abc " in record


def test_without_mem_beside_the_binary_no_session_is_paid_for(
    tmp_path: Path, tools: dw.Install
) -> None:
    world = make(tmp_path / "rs", "rs", tools)
    lone = tmp_path / "lone"
    lone.mkdir()
    shutil.copy2(tools.binary(ENTRY), lone / tools.binary(ENTRY).name)
    world.tools = dw.Install(lone, tools.hook)
    world.fake.plan(session(GOOD))
    outcome = world.capture("--write")
    assert outcome.code == 1 and "mem binary" in outcome.err and world.fake.calls == []
    assert not world.out.exists() and not world.python_drivers


def test_a_claim_mem_refuses_as_a_secret(tmp_path: Path, tools: dw.Install) -> None:
    secret = {**GOOD, "claim": "The key is AKIAIOSFODNN7EXAMPLE and it must never be committed."}
    pair = compare(tmp_path, tools, "--write", steps=lambda _: [session(secret)])
    assert outcomes(pair) == [("skipped", "refused: a secret")]


def test_a_codex_rollout_is_read(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        rows: list[dict] = [
            {"type": "session_meta", "payload": {"id": "s", "thread_source": "user"}}
        ]
        for role, part, text in [
            ("user", "input_text", OWNER),
            ("assistant", "output_text", "Ok."),
        ] * 4:
            content = [{"type": part, "text": text}]
            payload = {"type": "message", "role": role, "content": content}
            rows.append({"type": "response_item", "payload": payload})
        world.transcript.write_text(
            "".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8", newline="\n"
        )

    pair = compare(tmp_path, tools, "--write", setup=setup)
    assert outcomes(pair) == [("remembered", None)]


@pytest.mark.parametrize(
    ("step", "reason"),
    [
        (session(), None),
        (session(raw="not json"), "candidates.json is not valid JSON"),
        (session(raw="{}"), "candidates.json is not a JSON list"),
        (session(raw=" " * 1_000_001), "candidates file too large"),
        ({"result": "nothing written"}, "the session wrote no candidates.json"),
        (session(GOOD, error=True), "the session failed"),
        ({"silent": True}, "the session ended without a cost report"),
        ({"exit": 3}, "the session ended without a cost report"),
    ],
    ids=["no candidates", "bad json", "no list", "too large", "no file", "error", "silent", "exit"],
)
def test_how_a_session_ends(
    tmp_path: Path, tools: dw.Install, step: dict, reason: str | None
) -> None:
    pair = compare(tmp_path, tools, "--write", "--since-line", "0", steps=lambda _: [step])
    assert pair.result is not None and pair.result["reason"] == reason
    assert pair.out.code == (1 if reason else 0) and pair.result["modeled"]


@pytest.mark.parametrize(
    "case", ["repository", "link", "no transcript", "no project", "too short", "no claude"]
)
def test_a_window_that_starts_no_session(tmp_path: Path, tools: dw.Install, case: str) -> None:  # ruff: ignore[complex-structure] - one branch per case
    if case == "link" and WINDOWS:
        pytest.skip("a symlink needs a privilege there")

    def start(world: World) -> dw.Outcome:
        argv = list(world.argv())
        match case:
            case "repository":
                argv[4] = str(world.project / "out.json")
            case "link":
                world.out.parent.mkdir(parents=True)
                world.out.symlink_to(world.root / "elsewhere")
            case "no transcript":
                argv[2] = str(world.root / "sessions" / "missing.jsonl")
            case "no project":
                argv[6] = str(world.root / "missing")
            case "too short":
                argv += ["--since-line", "99"]
            case _:
                argv = argv[:7]
                world.env["PATH"] = str(world.root)
        return world.run(*argv)

    pair = compare(tmp_path, tools, start=start)
    assert pair.rs.fake.calls == []
    codes = {"no project": 2, "too short": 0}
    assert pair.out.code == codes.get(case, 1), pair.out


@pytest.mark.parametrize("value", ["0", "-1", "nan", "inf", "x"])
def test_a_budget_that_is_not_a_positive_number_is_refused(
    tmp_path: Path, tools: dw.Install, value: str
) -> None:
    # argparse and clap word the usage error differently: the code, stdout and the effects are compared
    pair = compare(tmp_path, tools, "--budget", value, same_err=False)
    assert pair.out.code == 2 and value in pair.out.err and pair.rs.fake.calls == []


def test_an_excluded_transcript_is_still_read_by_hand(tmp_path: Path, tools: dw.Install) -> None:
    def setup(world: World) -> None:
        (world.state / "capture").mkdir(parents=True)
        capture_state.exclude(world.state, world.transcript)

    pair = compare(tmp_path, tools, setup=setup)
    assert pair.out.code == 0 and len(pair.rs.fake.calls) == 1


@pytest.mark.parametrize("order", [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"])
def test_one_version_continues_from_what_the_other_wrote(
    tmp_path: Path, tools: dw.Install, order: tuple[str, str]
) -> None:
    """The second run reads the memory the first one wrote: the same result as two Python runs."""

    def twice(name: str, first: str, second: str) -> dict:
        world = make(tmp_path / name, first, tools)
        world.fake.plan(session(GOOD), session(GOOD))
        assert world.capture("--write").code == 0
        world.impl = second
        return shown(world, world.capture("--write"))

    mixed, python = twice("mixed", *order), twice("python", "py", "py")
    for part in ("outcome", "result", "project"):
        assert mixed[part] == python[part], part


@pytest.mark.skipif(WINDOWS, reason="POSIX signals")
def test_an_interrupt_ends_the_session_and_writes_nothing(
    tmp_path: Path, tools: dw.Install
) -> None:
    for impl in dw.IMPLS:
        world = make(tmp_path / impl, impl, tools)
        pid_file = world.root / "session.pid"
        wait = (
            "import pathlib, time\n"
            f"pathlib.Path({str(pid_file)!r}).write_text(str(os.getpid()))\n"
            "time.sleep(60)\n"
        )
        world.fake.plan({"py": wait})

        def session_pid(path: Path = pid_file) -> int:
            return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0

        ended, cleanup = dw.signal_run(world, world.argv("--write"), signal.SIGINT, session_pid)
        try:
            assert ended.code != 0 and ended.session_gone, (impl, ended)
            assert not world.out.exists(), impl
            time.sleep(0.1)
            assert not list((world.root / "tmp").glob("mem-capture-*")), impl
        finally:
            cleanup()


@pytest.mark.parametrize("command", ["auto", "sweep", "exclude", "ack"])
def test_the_other_commands_are_not_ported(tmp_path: Path, tools: dw.Install, command: str) -> None:
    world = make(tmp_path / "rs", "rs", tools)
    outcome = world.run(command)
    assert outcome.code == 2 and not outcome.out and command in outcome.err
    assert not world.python_drivers and not world.state.joinpath("capture").exists()


def test_python_writes_the_state_files_the_rust_tests_read(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    now = 1734000000.25
    monkeypatch.setattr(capture_state, "time", SimpleNamespace(time=lambda: now))
    capture_state.capture_dir(tmp_path).mkdir(parents=True)

    def golden(name: str) -> bytes:
        return (GOLDEN / name).read_bytes().rstrip(b"\r\n")

    path = capture_state.session_path(tmp_path, "s1")
    capture_state.save_session(tmp_path, "s1", 12, 1)
    assert path.read_bytes() == golden("session.json")
    capture_state.save_swept_size(tmp_path, "s1", 345)
    assert path.read_bytes() == golden("swept.json")
    capture_state.save_session(tmp_path, "s1", 20, 0)
    assert path.read_bytes() == golden("session-after-sweep.json")
    capture_state.note_sweep(tmp_path, now)
    capture_state.note_sweep(tmp_path, now)
    day = capture_state.capture_dir(tmp_path) / capture_state.SWEEP_DAY_NAME
    assert day.read_bytes() == golden("sweep-day.json")
    if not WINDOWS:  # the key is a hash of the resolved path
        capture_state.exclude(tmp_path, Path("/nonexistent-capture/é.jsonl"))
        excluded = capture_state.capture_dir(tmp_path) / "excluded.json"
        assert excluded.read_bytes() == golden("excluded.json")
