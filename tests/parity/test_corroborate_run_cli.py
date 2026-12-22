"""`mem-corroborate run` and `auto`: Python against the Rust binary, and a run one version was killed in, continued
by the other. On an interrupt the binary stops the passes of `auto` that are left and exits 130; Python swallows the
interrupt and goes on, so those cases run the binary alone.

Both sides run in the same folder, one after the other, so the paths, the keys that name a project in a sighting, the
fingerprints and the journal's hashes are equal as they are. Only what a run takes from the clock is masked."""

from __future__ import annotations

import datetime
import json
import os
import re
import shutil
import signal
import subprocess
import time
from typing import TYPE_CHECKING

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from memory_cli.memories import records
from parity import driver_world as dw
from parity.write_cli_world import write_launcher
from support import driver_install, process_mode
from support.executables import WINDOWS
from support.fakes.claude import FakeClaude
from support.fakes.codex import FakeCodex

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

ENTRY = "mem-corroborate"
INTERRUPTED = (130, -signal.SIGINT)
KEY = "aaaaaaaaaaaa"
CLAIM = "State the acceptance check in the brief before the work starts."
posix = pytest.mark.skipif(WINDOWS, reason="POSIX files and signals")


def record(claim: str, *sources: str, created: str = "2026-11-01") -> str:
    lines = "".join(f"- {s}\n" for s in sources)
    return (
        f"---\nkind: lesson\nclaim: {claim}\ncreated: '{created}'\nobserved: {len(sources)}\n"
        f"status: active\nsources:\n{lines}origin: transcript\nreach: general\nweight: light\n---\nbody\n"
    )


TWIN = {
    "p1/.memory/keep.md": record("Pin the toolchain before a release build.", "session s1"),
    "p1/.memory/drop.md": record(
        "Pin the toolchain version before building a release.", "session s2", created="2026-11-02"
    ),
}
PAIRS = {
    "p1/.memory/brief.md": record("Give a subagent its acceptance check.", "session s3"),
    "p2/.memory/check.md": record("Hand the check to a subagent up front.", "session s4"),
}
SECOND = {
    "p2/.memory/one.md": record("Zebra migration windows differ per region.", "session s5"),
    "p2/.memory/two.md": record(
        "Zebra migration windows differ for each region.", "session s6", created="2026-11-03"
    ),
}
GLOBAL = {
    "gmem/flaky.md": record("A flaky test may hide a real race.", f"session g1 project {KEY}")
}
NEW_SIGHTING = {"p1/.memory/race.md": record("A test that is flaky can hide a race.", "session s7")}


def group(*ids: str, claim: str = CLAIM) -> dict:
    return {"ids": list(ids), "claim": claim, "context": "when briefing a subagent"}


def verdict(n: int, **changes: object) -> dict:
    return {
        "group": n,
        "reason": "same",
        "same": True,
        "faithful": True,
        "general": True,
        **changes,
    }


def answers(*groups: dict, verdicts: list | None = None) -> list[dict]:
    """The steps of the two sessions: the proposal, then the verdicts (every group approved by default)."""
    said = verdicts if verdicts is not None else [verdict(n + 1) for n in range(len(groups))]
    return [
        {"write": {"groups.json": json.dumps({"groups": list(groups)})}},
        {"write": {"verdicts.json": json.dumps({"verdicts": said})}},
    ]


TWINS = group("p1:keep", "p1:drop", claim="Pin the toolchain before a release build.")
ACROSS = group("p1:brief", "p2:check")
ZEBRAS = group("p2:one", "p2:two", claim="Zebra migration windows differ per region.")


@pytest.fixture(scope="module")
def tools(tmp_path_factory: pytest.TempPathFactory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("corroborate-run-install"), (ENTRY,))


def world(root: Path, impl: str, tools: dw.Install, files: dict[str, str]) -> dw.World:
    """A fresh world at `root`: two projects in the registry, the global folder and `files`."""
    shutil.rmtree(root, ignore_errors=True)
    for folder in ("p1/.memory", "p2/.memory", "gmem", "data", "tmp", "fake"):
        (root / folder).mkdir(parents=True)
    for name, text in files.items():
        (root / name).write_text(text, encoding="utf-8", newline="\n")
    registry = {p: {"path": str(root / p), "seen": "2026-12-01"} for p in ("p1", "p2")}
    (root / "data" / "projects.json").write_text(json.dumps(registry), encoding="utf-8")
    fake = FakeClaude(root / "fake")
    fake.install()
    env = dw.environment(root, tools, fake) | {
        "MEM_MEMORIES": str(root / "gmem"),
        "PYTHONUTF8": "1",
        "MEM_COUNT_TEMP_PROJECTS": "1",
        "CLAUDE_CODE_EXECPATH": str(fake.binary),
        "TMPDIR": str(root / "tmp"),
        "TEMP": str(root / "tmp"),
        "TMP": str(root / "tmp"),
    }
    return dw.World(
        root, impl, ENTRY, tools, root / "gmem", root / "data" / "corroborate", fake, env
    )


SCRATCH = re.compile(r"mem-corroborate-(?:(?:fill|reword|digest)-)?[A-Za-z0-9_]{6,8}")
ISO = re.compile(r"\d{4}-\d\d-\d\d(T\d\d:\d\d:\d\d(\.\d+)?(Z|\+00:00)?)?")
NUMBERS = re.compile(r'"(started|finished|at|ms)": [0-9][0-9.e+-]*')


def mask(w: dw.World, data: bytes) -> str:
    text = SCRATCH.sub("<SCRATCH>", dw.norm(w, data.decode("utf-8", "replace")))
    return NUMBERS.sub(r'"\1": <n>', ISO.sub("<day>", text))


def contents(w: dw.World, folder: Path) -> dict[str, list[str]]:
    """Every file under `folder` by masked name, the clock values masked. `log.txt` holds each side's own wording of
    the steps, so only that it exists is compared; the journal's hash of a curation log covers its clock."""
    found: dict[str, list[str]] = {}
    for path in sorted(folder.rglob("*")) if folder.exists() else []:
        name = dw.STAMP.sub("<RUN>", path.relative_to(folder).as_posix())
        if path.is_dir() or path.name in {"run.lock", ".lock"}:
            text = ""
        elif path.name == "log.txt":
            text = "<log>"
        else:
            text = mask(w, path.read_bytes())
            if path.name == "seen.json":  # Python adds the marks in the order of a set
                text = json.dumps(json.loads(path.read_bytes()), sort_keys=True)
            if path.name == "journal.jsonl":
                text = re.sub(r'(curation-log", "created": \w+, "hash": )"\w+"', r"\1<h>", text)
        found.setdefault(name, []).append(text)
    return {name: sorted(texts) for name, texts in found.items()}


def shot(w: dw.World) -> dict:
    return {
        "state": contents(w, w.state),
        "gmem": contents(w, w.store),
        "p1": contents(w, w.root / "p1" / ".memory"),
        "p2": contents(w, w.root / "p2" / ".memory"),
        "calls": [mask(w, json.dumps(call).encode()) for call in dw.calls(w)],
    }


def told(w: dw.World, done: dw.Outcome) -> tuple[int, str, bool]:
    return (done.code, mask(w, done.out.encode()), bool(done.err))


def both(
    tmp_path: Path, tools: dw.Install, files: dict[str, str], scenario: Callable[[dw.World], list]
) -> tuple[list, dict]:
    """`scenario` on a Python world and on a Rust world at the same path: what it returns and every file is equal."""
    seen = []
    for impl in dw.IMPLS:
        w = world(tmp_path / "w", impl, tools, files)
        shown = scenario(w)
        seen.append((shown, shot(w)))
        if impl == "rs":
            assert w.native_drivers and not w.python_drivers
    assert seen[1][0] == seen[0][0]
    for part, value in seen[0][1].items():
        assert seen[1][1][part] == value, part
    return seen[1]


def runs(*plans: list[dict], args: tuple[str, ...] = ()) -> Callable[[dw.World], list]:
    """One `run` per plan, each with its own session steps."""

    def scenario(w: dw.World) -> list:
        out = []
        for plan in plans:
            w.fake.count_file.unlink(missing_ok=True)
            w.fake.plan(*plan)
            out.append(told(w, w.run("run", *args)))
        return out

    return scenario


def status(snapshot: dict) -> dict:
    return json.loads(snapshot["state"]["status.json"][0].replace("<t>", "0").replace("<n>", "0"))


def test_an_unreadable_seen_file_stops_the_run_and_is_not_written(tmp_path, tools):
    # wanted difference: Python reads it as empty and writes it anew, losing the refusal marks
    w = world(tmp_path / "w", "rs", tools, TWIN)
    w.state.mkdir(parents=True, mode=0o700)
    (w.state / "seen.json").write_bytes(b'{"refused": "\xff"}')
    w.fake.plan(*answers(TWINS))
    done = w.run("run")
    assert done.code == 1 and "seen.json unreadable" in done.out, done
    assert (w.state / "seen.json").read_bytes() == b'{"refused": "\xff"}'
    assert not dw.calls(w) and w.native_drivers and not w.python_drivers


def test_nothing_to_compare(tmp_path, tools):
    (done,), snap = both(tmp_path, tools, {}, runs([]))
    assert done[0] == 0 and "skipped: no lessons" in done[1]
    assert not snap["calls"] and "status.json" not in snap["state"]


def test_a_merge_then_an_unchanged_fingerprint(tmp_path, tools):
    (first, second), snap = both(tmp_path, tools, TWIN, runs(answers(TWINS), []))
    assert first[0] == 0 and "1 merges" in first[1], first
    assert second[1].endswith("skipped: nothing new\n") and len(snap["calls"]) == 2, second
    assert any("superseded" in text for text in snap["p1"]["drop.md"])


def test_a_new_global_lesson_from_two_projects(tmp_path, tools):
    (done,), snap = both(tmp_path, tools, PAIRS, runs(answers(ACROSS)))
    assert done[0] == 0 and "1 written" in done[1], done
    assert any(name.endswith(".md") for name in snap["gmem"])


def test_a_sighting_of_a_global_lesson(tmp_path, tools):
    sighting = group("g:flaky", "p1:race", claim="A flaky test may hide a real race.")
    (done,), _ = both(tmp_path, tools, GLOBAL | NEW_SIGHTING, runs(answers(sighting)))
    assert done[0] == 0 and "1 sightings" in done[1], done


def test_a_refused_group_waits_until_a_lesson_changes(tmp_path, tools):
    refused = answers(TWINS, verdicts=[verdict(1, same=False)])

    def scenario(w: dw.World) -> list:
        shown = runs(refused)(w)
        other = w.root / "p1" / ".memory" / "other.md"
        other.write_text(
            record("Read the log first.", "session s9"), encoding="utf-8", newline="\n"
        )
        return shown + runs(answers(TWINS)[:1])(w)

    (first, second), snap = both(tmp_path, tools, TWIN, scenario)
    assert "0 of 1 groups" in first[1] and "0 of 0 groups" in second[1], (first, second)
    assert len(snap["calls"]) == 3


@pytest.mark.parametrize(
    "plan",
    [
        [{"write": {"groups.json": "not json"}}],
        [{}],
        [answers(TWINS)[0], {"write": {"verdicts.json": "{half"}}],
        [answers(TWINS)[0], {}],
        answers(TWINS, verdicts=[]),
    ],
    ids=["propose-odd", "propose-none", "verify-odd", "verify-none", "unanswered"],
)
def test_an_odd_answer_retries_once_then_gives_up(tmp_path, tools, plan):
    (first, second), snap = both(tmp_path, tools, TWIN, runs(plan, plan))
    assert first[0] == 0 and second[0] == 1, (first, second)
    assert "gave up" in second[1]
    assert status(snap)["state"] == "failed"


@pytest.mark.parametrize(
    "plan",
    [
        [{**answers(TWINS)[0], "error": True, "cost": 0.25}],
        [{"exit": 1}],
        [{"silent": True}],
        [answers(TWINS)[0], {"exit": 1}],
    ],
    ids=["budget-used-up", "no-result", "no-cost", "verify-fails"],
)
def test_a_failed_session_saves_no_fingerprint(tmp_path, tools, plan):
    (done,), snap = both(tmp_path, tools, TWIN, runs(plan, args=("--budget", "0.25")))
    assert done[0] == 1 and "session error" in done[1], done
    assert "seen.json" not in snap["state"] and status(snap)["failure"]


@posix
@pytest.mark.skipif(not WINDOWS and os.geteuid() == 0, reason="root writes everywhere")
def test_a_mem_call_that_fails_half_way(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        locked = w.root / "p2" / ".memory"
        locked.chmod(0o500)
        try:
            return runs(answers(ACROSS))(w)
        finally:
            locked.chmod(0o700)

    (done,), snap = both(tmp_path, tools, PAIRS, scenario)
    assert "failed (tried again next run)" in done[1] and "1 written" in done[1], done
    assert "retry" in snap["state"]["seen.json"][0]


def test_a_dry_run_writes_the_plan_only(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        w.fake.plan(*answers(ACROSS))
        done = told(w, w.run("run", "--dry-run", "--out", str(w.root / "plan.json")))
        return [done, mask(w, (w.root / "plan.json").read_bytes())]

    (done, plan), snap = both(tmp_path, tools, PAIRS, scenario)
    assert done[0] == 0 and '"write_global"' in plan, (done, plan)
    assert not snap["state"] and not snap["gmem"]


def test_a_reviewed_groups_file_starts_no_session(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        given = w.root / "groups.json"
        given.write_text(json.dumps({"groups": [TWINS]}), encoding="utf-8")
        return [told(w, w.run("run", "--groups", str(given)))]

    (done,), snap = both(tmp_path, tools, TWIN, scenario)
    assert "1 merges" in done[1] and not snap["calls"]


def test_codex_runs_both_sessions(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        fake = FakeCodex(w.root / "fake")
        steps = [
            {"py": f"open({name!r}, 'w').write({text!r})", "answer": "done"}
            for step in answers(TWINS)
            for name, text in step["write"].items()
        ]
        fake.plan(*steps)
        w.env |= {
            "MEM_CODEX": str(fake.binary),
            "FAKE_CODEX_PLAN": str(fake.plan_file),
            "FAKE_CODEX_COUNT": str(fake.count_file),
            "FAKE_CODEX_LOG": str(fake.log_file),
        }
        done = told(w, w.run("run", "--runner", "codex"))
        return [done, [mask(w, call["prompt"].encode()) for call in fake.calls]]

    (done, prompts), _ = both(tmp_path, tools, TWIN, scenario)
    assert done[0] == 0 and len(prompts) == 2, done


@pytest.mark.parametrize(
    ("args", "env", "reason"),
    [
        (("--claude", ""), {}, "no claude"),
        (("--runner", "codex"), {"PATH": "", "MEM_CODEX": "nowhere"}, "no codex"),
        ((), {"MEM_RUNNER": "other"}, "runner setting"),
    ],
    ids=["no-claude", "no-codex", "bad-setting"],
)
def test_a_missing_runner_fails_the_run(tmp_path, tools, args, env, reason):
    def scenario(w: dw.World) -> list:
        return [told(w, w.run("run", *args, env=env))]

    (done,), snap = both(tmp_path, tools, TWIN, scenario)
    assert done[0] == 1 and reason in done[1], done
    assert status(snap)["failure"]["reason"] == reason


def test_a_busy_lock_skips_the_run(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        w.state.mkdir(parents=True, mode=0o700)
        held = locks.open_lock(w.state / "run.lock")
        locks.try_lock(held)
        try:
            return [told(w, w.run("run"))]
        finally:
            locks.release(held)

    (done,), snap = both(tmp_path, tools, TWIN, scenario)
    assert "another run holds the lock" in done[1] and not snap["calls"]


@posix
def test_an_interrupted_session_leaves_no_fingerprint_and_a_free_lock(tmp_path, tools):
    wait = "import time\nopen('pid', 'w').write(str(os.getpid()))\ntime.sleep(30)"

    def scenario(w: dw.World) -> list:
        w.fake.plan({"py": wait})

        def pid() -> int:
            found = list(w.state.glob("runs/*/propose/pid"))
            return int(found[0].read_text() or 0) if found else 0

        w.commands.append([*w.command, "run"])  # `signal_run` starts it itself
        stopped, cleanup = dw.signal_run(w, ("run",), signal.SIGINT, pid)
        try:
            for path in w.state.glob("runs/*/propose/pid"):
                path.unlink()
            held = locks.is_held(w.state / "run.lock")
            return [stopped.code in INTERRUPTED, stopped.session_gone, held]
        finally:
            cleanup()

    shown, snap = both(tmp_path, tools, TWIN, scenario)
    assert shown == [True, True, False]
    assert status(snap)["state"] == "running" and "seen.json" not in snap["state"]
    assert "log.jsonl" not in snap["state"]


def test_undo_of_a_run(tmp_path, tools):
    def scenario(w: dw.World) -> list:
        ran = runs(answers(TWINS, ACROSS))(w)
        (folder,) = (w.state / "runs").iterdir()
        return [*ran, told(w, w.run("undo", folder.name))]

    (_, undone), snap = both(tmp_path, tools, TWIN | PAIRS, scenario)
    assert undone[0] == 0, undone
    assert snap["p1"]["drop.md"][0] == ISO.sub("<day>", TWIN["p1/.memory/drop.md"])


def killed_after_the_first_group(w: dw.World) -> None:
    """A run killed while it looks at the second group: a FIFO as that project's curation log holds it there."""
    log = w.root / "p2" / ".memory" / records.CURATION_LOG
    os.mkfifo(log)
    w.fake.plan(*answers(TWINS, ZEBRAS))
    env = {**w.env, **({"MEM_IMPL": "python"} if w.impl == "py" else {})}
    driver = subprocess.Popen(
        [*w.command, "run"],
        env=env,
        cwd=w.root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        size, since = -1, time.monotonic()
        end = since + dw.BOUND
        while time.monotonic() - since < 3 or size <= 0:
            assert time.monotonic() < end and driver.poll() is None, (
                "the run did not stop at the FIFO"
            )
            found = list(w.state.glob("runs/*/journal.jsonl"))
            now = found[0].stat().st_size if found else 0
            if now != size:
                size, since = now, time.monotonic()
            time.sleep(0.1)
    finally:
        driver.kill()
        driver.wait(timeout=dw.BOUND)
        log.unlink()


@posix
def test_a_killed_run_is_continued_by_either_version(tmp_path, tools):
    ends = {}
    for first, second in (("py", "py"), ("py", "rs"), ("rs", "py")):
        w = world(tmp_path / "w", first, tools, TWIN | SECOND)
        killed_after_the_first_group(w)
        assert not locks.is_held(w.state / "run.lock")
        half = shot(w)
        assert "seen.json" not in half["state"] and status(half)["state"] == "running"
        w.impl = second
        (done,) = runs(answers(ZEBRAS))(w)
        assert done[0] == 0 and "1 merges" in done[1], (first, second, done)
        ends[first, second] = (done, half, shot(w))
    assert ends["py", "rs"] == ends["py", "py"]
    assert ends["rs", "py"] == ends["py", "py"]


@posix
@pytest.mark.parametrize(("first", "second"), [("py", "rs"), ("rs", "py")])
def test_a_killed_run_is_undone_by_the_other_version(tmp_path, tools, first, second):
    w = world(tmp_path / "w", first, tools, TWIN | SECOND)
    before = shot(w)
    killed_after_the_first_group(w)
    assert shot(w)["p1"] != before["p1"]
    ((folder,), w.impl) = (sorted((w.state / "runs").iterdir()), second)
    done = w.run("undo", folder.name)
    assert done.code == 0 and "undone" in done.out, done
    assert shot(w)["p1"] == before["p1"]


@pytest.mark.parametrize(("first", "second"), [("py", "rs"), ("rs", "py")])
def test_a_run_killed_after_seen_json_is_closed_by_the_other_version(
    tmp_path, tools, first, second
):
    """`seen.json` is saved before the status: a run killed in between left `running` and the fingerprint."""
    w = world(tmp_path / "w", first, tools, TWIN)
    (done,) = runs(answers(TWINS))(w)
    assert done[0] == 0, done
    status_file = w.state / "status.json"
    saved = json.loads(status_file.read_text(encoding="utf-8"))
    status_file.write_text(json.dumps({**saved, "state": "running"}), encoding="utf-8")
    seen = (w.state / "seen.json").read_bytes()
    w.impl = second
    (done,) = runs([])(w)
    assert done[0] == 0 and "skipped" in done[1], done
    assert (w.state / "seen.json").read_bytes() == seen and len(dw.calls(w)) == 2


# ---- `auto`: what a hook starts ------------------------------------------------------------------------------------

OPTION = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
ON = {OPTION: "true"}
EVERY_PASS = {
    **ON,
    "CLAUDE_PLUGIN_OPTION_AUTO_REWORD": "true",
    "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT": "digest",
}
ENVS = {
    "the option off": {OPTION: "TRUE"},
    "run and fill": ON,
    "every pass": EVERY_PASS,
    "loaded rules off": {**EVERY_PASS, "CLAUDE_PLUGIN_OPTION_LOADED_RULES": "false"},
    "loaded rules off by the variable": {**EVERY_PASS, "MEM_LOADED_RULES": "off"},
}
posix = pytest.mark.skipif(WINDOWS, reason="signals to a child are POSIX")


@pytest.mark.parametrize("options", ENVS.values(), ids=ENVS)
def test_auto_runs_the_passes_its_options_ask(tmp_path, tools, options):
    def scenario(w: dw.World) -> list:
        # the sessions after the two of the run write no file: the passes that ask end as failed sessions
        w.fake.plan(*answers(TWINS), *[{}] * 4)
        return [told(w, w.run("auto", env=options))]

    (done,), shot = both(tmp_path, tools, TWIN | GLOBAL, scenario)
    assert done == (0, "", False)
    assert bool(shot["state"]) == (options[OPTION] == "true")


def test_auto_with_no_mem_beside_the_binary_says_so_in_the_log(tmp_path, tools):
    folder = tmp_path / "alone"
    folder.mkdir()
    shutil.copy2(tools.binary(ENTRY), folder / tools.binary(ENTRY).name)
    w = world(tmp_path / "w", "rs", dw.Install(bin=folder, hook=tools.hook), {})
    done = w.run("auto", env=EVERY_PASS)
    assert (done.code, done.out, done.err) == (0, "", "")
    lines = (w.state / "log.jsonl").read_text(encoding="utf-8").splitlines()
    passes = {k: v for x in lines for k, v in json.loads(x).items() if k in {"fill", "reword"}}
    assert passes.keys() == {"fill", "reword"}
    assert all("mem binary" in found["stopped"] for found in passes.values())


def seed_digest(w: dw.World) -> None:
    """Global lessons with a short form and a topic: nothing for the fill, something for the digest."""
    for claim, short in (
        ("Pin the toolchain before a release build.", "Pin it before a release."),
        ("Read the whole failing output before a change.", "Read it all first."),
    ):
        made = records.write_memory(
            w.store,
            "global",
            kind="lesson",
            claim=claim,
            body="b\n",
            today=datetime.date.today(),
            origin="transcript",
            reach="general",
            weight="light",
            topic="briefing",
            sources=["session s5 project aaaaaaaaaaaa", "session s6 project bbbbbbbbbbbb"],
        )
        records.update(made, datetime.date.today(), short=short, short_by="model", triage=None)


# seen in two sessions: a lesson that loads as a rule, so the fill asks for its short form
LONE = {
    "p1/.memory/one.md": record(
        "Pin the toolchain before a release build.", "session s1", "session s2"
    )
}
# where the signal lands: the files of the world, the sessions that end before it, the passes the log then shows
STOPS = {
    "in the run": (TWIN, [], []),
    "in the fill": (LONE, [{"write": {"groups.json": '{"groups": []}'}}], ["run"]),
    "in the digest": (
        {},
        [{"write": {"groups.json": '{"groups": []}'}}],
        ["run", "fill", "reword"],
    ),
}


@posix
@pytest.mark.parametrize("stop", STOPS)
def test_an_interrupt_stops_the_passes_that_are_left(tmp_path, tools, stop):
    files, before, logged = STOPS[stop]
    w = world(tmp_path / "w", "rs", tools, files)
    if stop == "in the digest":
        seed_digest(w)
    pid_file = w.root / "session.pid"
    py = f"import time\nopen({str(pid_file)!r}, 'w').write(str(os.getpid()))\ntime.sleep(60)"
    w.fake.plan(*before, {"py": py})
    w.env.update(EVERY_PASS)

    def session_pid() -> int:
        return int(pid_file.read_text(encoding="utf-8") or 0) if pid_file.exists() else 0

    ended, cleanup = dw.signal_run(w, ("auto",), signal.SIGINT, session_pid)
    try:
        assert ended.session_gone and ended.code == 128 + signal.SIGINT
        assert not locks.is_held(w.state / "run.lock")
        log = w.state / "log.jsonl"
        lines = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
        keys = [json.loads(x) for x in lines]
        found = [next((k for k in ("fill", "reword", "digest") if k in x), "run") for x in keys]
        assert found == logged
        assert not (w.root / "data" / "rules-digest.json").exists()
    finally:
        assert not cleanup()


def test_a_hooks_start_reaches_rust_and_its_killed_tree_frees_the_lock(tmp_path, tools):
    """A hook starts `python -m memory_cli --bin mem-corroborate`: the binary beside that interpreter answers, and
    on Windows, where the interpreter waits for it, killing the tree leaves no holder of the lock."""
    w = world(tmp_path / "w", "rs", tools, TWIN)
    root = w.root / "install"
    log = w.root / "python-starts.log"
    scripts = driver_install.create(root, log)
    driver_install.forbid_python_entry(root, "corroborate")
    if not WINDOWS:
        write_launcher(scripts / "mem-py", f"#!{scripts / 'python'}\n")
    for name in ("mem", ENTRY):
        shutil.copy2(tools.binary(name), scripts / tools.binary(name).name)
    args = ["-P", "-m", "memory_cli", "--bin", ENTRY, "auto"]
    env = {k: v for k, v in w.env.items() if k not in {"PYTHONPATH", "MEM_TEST_START_LOG"}}
    pid_file = w.root / "session.pid"
    py = f"import time\nopen({str(pid_file)!r}, 'w').write(str(os.getpid()))\ntime.sleep(60)"
    w.fake.plan({"py": py})
    hook = subprocess.Popen(
        [str(driver_install.python_in(scripts)), *args],
        env={**env, **ON},
        cwd=w.root,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=not WINDOWS,
    )
    try:
        dw.wait_for(lambda: pid_file.exists() and pid_file.read_text(), "the session to start")
    finally:
        process_mode._kill_tree(hook)  # pyright: ignore[reportPrivateUsage]
        hook.wait(timeout=dw.BOUND)
        # POSIX: a session in a group of its own outlives the tree
        if not WINDOWS and pid_file.exists() and dw.alive(int(pid_file.read_text())):
            os.kill(int(pid_file.read_text()), signal.SIGKILL)
    drivers = [start for start in driver_install.starts(log) if ENTRY in start[1]]
    assert drivers == [("", args)], "a Python driver ran"
    lock = jobs.take_run_lock(w.state)
    assert lock is not None, "the killed tree still holds the run lock"
    locks.release(lock)
