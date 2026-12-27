"""`mem-auto` in Rust against the Python entry, each on its own equal store: outcome, state folder, store, history and
sessions; then a run killed in a phase by one version and finished by the other. The process world is
`parity/driver_world.py` over the store of `parity/integrate_run_world.py` (synthesis `alpha` and loose notes); the
split cases add a synthesis that has a split candidate."""

from __future__ import annotations

import hashlib
import json
import os
import re
import signal
import subprocess
import sys
import time
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import jobs, resources
from memory_cli.syntheses import units
from parity import driver_world as dw
from parity import integrate_run_world as irw
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = [
    pytest.mark.slow,
    pytest.mark.skipif(not process_mode.rust(), reason="compares the Rust binary with Python"),
]
posix_signals = pytest.mark.skipif(sys.platform == "win32", reason="signals the driver by pid")

ENTRY = "mem-auto"
ON = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION"
CURATOR = {"result": "applied 0, left 0", "cost": 0.05}
NONE = {"result": "none", "cost": 0.02}
IDENT = re.compile(r"\b(integrate|auto|split)([/\\]+)[0-9a-f]{12}\b")
WINDOW = re.compile(r'("window": )[0-9][0-9.e+-]*')
DATE = re.compile(r"\d{4}-\d{2}-\d{2}(?:[ T]\d{2}:\d{2}(?::\d{2})?(?:[+-]\d{4}|Z)?)?")
SUFFIX = re.compile(r"<RUN>-[0-9a-f]{6}")  # a split run folder ends in six random digits
RECEIPT = re.compile(
    rf"(?!{'cd' * 16})\b[0-9a-f]{{32}}(?=\.json)"
)  # a receipt is named after its random group
PARENT = "General introduction.\n\nSources: [n5](../knowledge/test/n5.md)"


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    return dw.install(tmp_path_factory.mktemp("auto-install"), (ENTRY,))


def make(root: Path, impl: str, tools: dw.Install) -> irw.World:
    world = irw.make(root, impl, tools)
    world.entry = ENTRY
    world.env[ON] = "true"
    return world


def auto_dir(world: irw.World) -> Path:
    return world.auto


def status(world: irw.World) -> dict:
    return jobs.read_json(auto_dir(world) / "status.json")


def write_status(**data) -> Callable[[irw.World], None]:
    """The status an earlier Python run left."""

    def setup(world: irw.World) -> None:
        jobs.private_dir(auto_dir(world))
        jobs.write_json(auto_dir(world) / "status.json", data)

    return setup


def run_args(world: irw.World, *extra: str, threshold: str = "3") -> tuple[str, ...]:
    return ("run", "--claude", str(world.fake.binary), "--threshold", threshold, *extra)


def masked(found):
    """What differs between two equal runs: state folder ids, dates and the clock values of the status."""
    if isinstance(found, str):
        found = RECEIPT.sub("<GROUP>", found)
        found = SUFFIX.sub("<RUN>", IDENT.sub(r"\1\2<ID>", found))
        return DATE.sub("<DATE>", WINDOW.sub(r"\1<t>", found))
    if isinstance(found, dict):
        return {masked(key): masked(value) for key, value in found.items()}
    if isinstance(found, (list, tuple)):
        return [masked(each) for each in found]
    return found


def snapshot(world: irw.World, outcome: dw.Outcome | None = None) -> Any:
    return masked(irw.snapshot(world, outcome))


def same(py: irw.World, rs: irw.World, outs=(None, None)) -> None:
    left, right = snapshot(py, outs[0]), snapshot(rs, outs[1])
    for part, expected in left.items():
        got = right[part]
        if isinstance(expected, dict):
            for name in sorted(expected.keys() | got.keys()):
                assert expected.get(name) == got.get(name), (part, name)
        assert expected == got, part


def pair(tmp_path: Path, tools: dw.Install) -> tuple[irw.World, irw.World]:
    """Two equal worlds, Python's and Rust's."""
    return make(tmp_path / "py", "py", tools), make(tmp_path / "rs", "rs", tools)


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    plan: tuple[dict, ...] = (),
    *,
    setup: Callable[[irw.World], None] | None = None,
    threshold: str = "3",
    extra: tuple[str, ...] = (),
) -> tuple[irw.World, irw.World]:
    worlds = pair(tmp_path, tools)
    outs = []
    for world in worlds:
        if setup is not None:
            setup(world)
        world.fake.plan(*plan)
        outs.append(world.start(*run_args(world, *extra, threshold=threshold)))
    py, rs = worlds
    same(py, rs, outs)
    assert rs.native_drivers and not rs.python_drivers
    return py, rs


def unset(world: irw.World) -> None:
    del world.env[ON]


def not_exactly_true(world: irw.World) -> None:
    world.env[ON] = "TRUE"


def held_mark(world: irw.World) -> None:
    write_status(state="failed", finished=time.time(), retry=["integrate"], retry_held=True)(world)


@pytest.mark.parametrize(
    ("setup", "threshold"),
    [(unset, "3"), (not_exactly_true, "3"), (None, "1000"), (held_mark, "1000")],
    ids=["option-unset", "option-not-true", "under-threshold", "held-retry"],
)
def test_nothing_starts(tmp_path, tools, setup, threshold):
    py, rs = compare(tmp_path, tools, setup=setup, threshold=threshold)
    assert rs.fake.calls == [] and not (auto_dir(rs) / "runs").exists()
    assert status(rs).get("state") == status(py).get("state")


def due_topic(world: irw.World) -> None:
    """Eight biology notes and no synthesis of that topic: the run synthesizes it."""
    body = (
        "## Claim\n\nx\n\n## Evidence\n\nx\n\n## Applies when\n\nx\n\n## Does not apply when\n\nx\n"
    )
    for number in range(8):
        world.mem(
            "new", "knowledge", "--slug", f"bio-{number}", "--claim", f"Cell fact {number}.", "--topics", "biology",
            "--confidence", "low", "--level", "basic", "--origin", "experience",
            "--body-file", world.write(f"bio-{number}.md", body),
        )  # fmt: skip


@pytest.mark.parametrize(
    "case",
    [
        ((CURATOR, NONE), (), "ok", []),
        (({**CURATOR, "cost": 2.0},), (), "ok", ["integrate", "split"]),
        ((CURATOR, {**NONE, "cost": 0.95}), ("--budget", "1"), "ok", ["split"]),
        ((CURATOR, {**NONE, "cost": 1.5}), ("--budget", "1"), "failed", ["integrate", "split"]),
        (({"exit": 1},), (), "failed", ["integrate", "split"]),
        ((CURATOR, {"result": "boom", "error": True}), (), "failed", ["integrate", "split"]),
        (({**CURATOR, "error": True}, NONE), (), "failed", []),
        (({**CURATOR, "cost": 3.0},), (), "failed", ["integrate", "split"]),
    ],
    ids=[
        "full-run",
        "budget-used-by-the-curator",
        "budget-used-by-integrate",
        "integrate-overspends",
        "curator-without-a-cost",
        "failing-integrate-marks-split",
        "curator-error-goes-on",
        "curator-over-the-budget",
    ],
)
def test_a_run_matches_python(tmp_path, tools, case):
    plan, extra, state, retry = case
    _, rs = compare(tmp_path, tools, plan, extra=extra)
    assert (status(rs)["state"], status(rs)["retry"]) == (state, retry), status(rs)


def test_the_synthesis_of_a_due_topic_runs_in_the_run_and_its_failure_is_the_runs(tmp_path, tools):
    writer = {"result": "no file", "cost": 0.1}
    _, rs = compare(tmp_path, tools, (CURATOR, writer, NONE), setup=due_topic)
    assert "topic biology: failed" in status(rs)["reason"], status(rs)
    assert rs.fake.calls[1]["argv"] != rs.fake.calls[0]["argv"]


def marked(world: irw.World) -> None:
    now = time.time()
    write_status(
        state="failed", started=now, finished=now, window=now, reason="x", retry=["integrate"], retry_held=False,
        failure={"at": now, "reason": "x", "log": "l"},
    )(world)  # fmt: skip


@pytest.mark.parametrize(
    ("plan", "held"),
    [((NONE,), False), (({"result": "boom", "error": True},), True)],
    ids=["clears-the-mark", "fails-and-is-held"],
)
def test_a_retry_only_run_runs_the_marked_phase_and_keeps_the_window(tmp_path, tools, plan, held):
    _, rs = compare(tmp_path, tools, plan, setup=marked, threshold="1000")
    found = status(rs)
    assert found["retry_held"] is held and found["window"] < found["finished"], found
    assert len(rs.fake.calls) == 1


def test_a_synthesis_session_without_a_cost_stops_the_run_before_integration(tmp_path, tools):
    _, rs = compare(tmp_path, tools, (CURATOR, {"exit": 1}), setup=due_topic)
    found = status(rs)
    assert found["state"] == "failed" and found["retry"] == ["integrate", "split"], found
    assert len(rs.fake.calls) == 2


def split_marked(world: irw.World) -> None:
    write_status(state="failed", finished=time.time(), window=time.time(), retry=["split"])(world)


def held_long_ago(world: irw.World) -> None:
    """A held mark whose count window is old, so the records since it start a full run."""
    write_status(state="failed", finished=1.0, window=1.0, retry=["integrate"], retry_held=True)(
        world
    )


@pytest.mark.parametrize(
    ("setup", "threshold", "sessions"),
    [(split_marked, "1000", 0), (held_long_ago, "3", 2)],
    ids=["split-mark-runs-split-alone", "a-full-run-clears-the-hold"],
)
def test_the_marks_an_earlier_run_left(tmp_path, tools, setup, threshold, sessions):
    _, rs = compare(tmp_path, tools, (CURATOR, NONE), setup=setup, threshold=threshold)
    found = status(rs)
    assert found["state"] == "ok" and found["retry"] == [] and found["retry_held"] is False, found
    assert len(rs.fake.calls) == sessions


def test_a_run_finds_the_lock_busy_and_leaves(tmp_path, tools):
    held = []

    def take(world: irw.World) -> None:
        held.append(jobs.take_run_lock(auto_dir(world)))

    try:
        _, rs = compare(tmp_path, tools, setup=take)
    finally:
        for fd in held:
            os.close(fd)
    assert rs.fake.calls == [] and status(rs) == {}


def stale(world: irw.World) -> None:
    write_status(state="running", started=time.time() - 7200, log="gone", retry=["split"])(world)


def never_ran(world: irw.World) -> None:
    del world


def failed_held(world: irw.World) -> None:
    write_status(
        state="failed", started=time.time(), cost=0.25, reason="boom", log="l", retry=["split", "integrate", "other"],
        retry_held=True, failure={"at": time.time(), "reason": "boom", "log": "l"},
    )(world)  # fmt: skip


@pytest.mark.parametrize("setup", [never_ran, stale, failed_held, marked])
@pytest.mark.parametrize(
    "args",
    [("status",), ("ack",), ("due",), ("due", "--threshold", "1000")],
    ids=["status", "ack", "due", "due-under"],
)
def test_status_ack_and_due_read_and_close_what_python_wrote(tmp_path, tools, setup, args):
    worlds = pair(tmp_path, tools)
    outs = []
    for world in worlds:
        setup(world)
        outs.append(world.start(*args))
    same(worlds[0], worlds[1], outs)
    assert worlds[1].native_drivers and not worlds[1].python_drivers


def test_a_stale_running_status_is_kept_as_the_failure_of_the_next_run(tmp_path, tools):
    _, rs = compare(tmp_path, tools, (CURATOR, NONE), setup=stale)
    assert status(rs)["failure"]["reason"] == "the run did not finish"


@pytest.mark.parametrize(
    "args",
    [
        ("run", "--store", "{root}/none"),
        ("status", "--store", "{root}/none"),
        ("run", "--runner", "codex"),
    ],
    ids=["run-without-a-store", "status-without-a-store", "codex"],
)
def test_refusals(tmp_path, tools, args):
    worlds = pair(tmp_path, tools)
    outs = [world.run(*(a.format(root=world.root) for a in args)) for world in worlds]
    same(worlds[0], worlds[1], outs)
    assert worlds[1].native_drivers and not worlds[1].python_drivers


def test_the_self_check_passes_and_starts_no_session(tmp_path, tools):
    world = make(tmp_path, "rs", tools)
    done = world.run("--self-check")
    assert (done.code, done.out.splitlines()[-1], done.err) == (0, "self-check passed", "")
    assert world.fake.calls == [] and not world.python_drivers


# -- interrupts and kills ----------------------------------------------------------------------------------------


def hanging(pid_file: Path) -> dict:
    """A session that says its pid and then does not end."""
    return {
        "py": f"open({str(pid_file)!r}, 'w').write(str(os.getpid())); import time; time.sleep(60)"
    }


def pid_in(pid_file: Path) -> Callable[[], int]:
    return lambda: int(pid_file.read_text(encoding="utf-8") or 0) if pid_file.exists() else 0


@posix_signals
@pytest.mark.parametrize(
    ("before", "setup"),
    [((), None), ((CURATOR,), None), ((CURATOR,), "split")],
    ids=["in-curate", "in-integrate", "in-split"],
)
def test_an_interrupt_stops_the_run_and_leaves_it_to_the_next(tmp_path, tools, before, setup):
    worlds = pair(tmp_path, tools)
    for world in worlds:
        pid_file = world.root / "session.pid"
        if setup:
            splittable(world)
        world.fake.plan(*before, hanging(pid_file))
        signalled, cleanup = dw.signal_run(
            world, (*run_args(world), "--store", str(world.store)), signal.SIGINT, pid_in(pid_file)
        )
        cleanup()
        assert signalled.session_gone and signalled.code != 0, (world.impl, signalled)
        assert status(world)["state"] == "running", (world.impl, status(world))
        assert len(world.fake.calls) == len(before) + 1, "a session started after the interrupt"
    py, rs = worlds
    assert status(py).get("retry") == status(rs).get("retry")
    assert rs.history() == py.history()


KILL = {"py": "import signal; os.kill(os.getppid(), signal.SIGKILL)"}


def killed_then_finished(world: irw.World, first: str, second: str) -> dw.Outcome:
    """`first` runs the curator and is killed in the place session; `second` runs what is left marked."""

    def start(impl: str) -> dw.Outcome:
        world.impl = impl
        return world.start(*run_args(world))

    world.fake.plan(CURATOR, KILL, NONE)
    assert start(first).code == -signal.SIGKILL
    assert status(world)["state"] == "running" and status(world)["retry"] == ["integrate"]
    return start(second)


@posix_signals
def test_a_run_killed_in_a_phase_is_finished_by_the_other_version(tmp_path, tools):
    ends = []
    for first, second in (("py", "rs"), ("rs", "py")):
        world = make(tmp_path / first, first, tools)
        out = killed_then_finished(world, first, second)
        assert out.code == 0 and status(world)["state"] == "ok" and status(world)["retry"] == [], (
            status(world)
        )
        assert len(world.fake.calls) == 3, "the retry runs the marked phase alone"
        ends.append((world, out))
    same(ends[0][0], ends[1][0], (ends[0][1], ends[1][1]))


@pytest.mark.parametrize(
    ("first", "second"), [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"]
)
def test_a_run_killed_with_its_tree_by_one_version_is_finished_by_the_other(
    tmp_path, tools, first, second
):
    """No lock outlives a killed tree: the next run takes the run lock and runs the marked phase."""
    world = make(tmp_path / "cross", first, tools)
    pid_file = world.root / "session.pid"
    world.fake.plan(CURATOR, hanging(pid_file))
    dw.kill_tree_midway(world, (*run_args(world), "--store", str(world.store)), pid_in(pid_file))
    dw.assert_lock_comes_free(auto_dir(world))
    assert status(world)["state"] == "running" and status(world)["retry"] == ["integrate"]
    world.fake.count_file.unlink(missing_ok=True)
    world.fake.plan(NONE)
    world.impl = second
    out = world.start(*run_args(world))
    assert out.code == 0 and status(world)["state"] == "ok" and status(world)["retry"] == [], (
        out,
        status(world),
    )


# -- the split phase ---------------------------------------------------------------------------------------------


def body_of() -> str:
    refs = [f"[n{i}](../knowledge/test/n{i}.md)" for i in range(5)]
    return "There were 42 cases. " + " ".join(refs) + "\n\nSources: " + ", ".join(refs)


def splittable(world: irw.World) -> None:
    """A part `parent#part` that five notes of the child topic `child` sit in."""
    root, body = world.store, body_of()
    (root / "topics.yaml").write_text(
        "root: {}\nchild:\n  parent: root\n", encoding="utf-8", newline="\n"
    )
    notes = root / "knowledge" / "test"
    notes.mkdir(parents=True, exist_ok=True)
    for old in root.glob("knowledge/**/*.md"):
        old.unlink()
    (root / "syntheses" / "alpha.md").unlink()
    (root / "syntheses" / "parent.md").write_text(
        "---\ntitle: Parent\ntopics: [root]\ncreated: '2026-01-01'\nupdated: '2026-01-01'\n---\n\n## Summary\n\n"
        f"Summary.\n\n## Before\n\nBefore.\n\n## Part\n\n{body}\n\n## After\n\nAfter.\n",
        encoding="utf-8",
        newline="\n",
    )
    for i in range(7):
        topic = "child" if i < 5 else "root"
        stamp = units.fingerprint(body) if i < 6 else "stale"
        (notes / f"n{i}.md").write_text(
            f"---\ntopics: [{topic}]\nclaim: Claim {i}\npart_of: parent#part\npart_of_hash: {stamp}\n---\n\nNote.\n",
            encoding="utf-8",
            newline="\n",
        )
    world.mem("history", "commit", "-m", "split world")


def moves_a_note(store: Path) -> str:
    return f"p = {str(store / 'knowledge/test/n5.md')!r}; t = open(p).read(); open(p, 'w', newline='\\n').write(t.replace('[root]', '[child]'))"


def editor(py: str = "") -> dict:
    answer = {"parent_text": PARENT, "child_heading": "Details", "child_text": body_of()}
    return {"result": json.dumps(answer), "cost": 0.02, "py": py}


def checker(py: str = "") -> dict:
    """Approves the digest its prompt names."""
    approve = (
        "import re; d = re.search(r'\"digest\": \"([0-9a-f]{64})\"', argv[argv.index('-p') + 1]).group(1); "
        "step['result'] = json.dumps({'digest': d, 'verdict': 'approve'})"
    )
    return {"cost": 0.02, "py": f"{approve}\n{py}"}


def files(world: irw.World) -> dict[str, bytes]:
    skip = {".git", ".split-history", ".split-recovery"}
    return {
        path.relative_to(world.store).as_posix(): path.read_bytes()
        for path in world.store.rglob("*")
        if path.is_file() and not skip & set(path.relative_to(world.store).parts)
    }


def split_compare(tmp_path, tools, plan: Callable[[irw.World], tuple[dict, ...]], setup=splittable):
    worlds = pair(tmp_path, tools)
    outs, befores = [], []
    for world in worlds:
        setup(world)
        befores.append(files(world))
        world.fake.plan(*plan(world))
        outs.append(world.start(*run_args(world)))
    same(worlds[0], worlds[1], outs)
    assert dw.ran_natively(worlds[1])
    return worlds[1], befores[1]


def log_of(world: irw.World) -> str:
    return next((auto_dir(world) / "runs").glob("*/log.txt")).read_text(encoding="utf-8")


def test_a_split_is_applied_and_its_undo_restores_the_store(tmp_path, tools):
    rs, before = split_compare(tmp_path, tools, lambda _: (CURATOR, editor(), checker()))
    assert status(rs)["state"] == "ok" and (rs.store / "syntheses" / "child.md").exists(), log_of(
        rs
    )
    group = re.search(r"mem synthesis split --undo ([0-9a-f]{32})", log_of(rs))
    assert group, log_of(rs)
    rs.mem("synthesis", "split", "--undo", group.group(1))
    assert files(rs).keys() >= before.keys() and {
        k: files(rs)[k] for k in before if k != ".curation-log"
    } == {k: v for k, v in before.items() if k != ".curation-log"}
    assert not (rs.store / "syntheses" / "child.md").exists()


@pytest.mark.parametrize(
    ("plan", "words"),
    [
        (lambda w: (CURATOR, editor(moves_a_note(w.store)), checker()), "preview refused"),
        (lambda w: (CURATOR, editor(), checker(moves_a_note(w.store))), "--apply failed"),
    ],
    ids=["snapshot-gone-stale-before-the-preview", "store-changed-after-the-checker-approved"],
)
def test_a_store_that_changed_under_a_split_keeps_the_change(tmp_path, tools, plan, words):
    rs, before = split_compare(tmp_path, tools, plan)
    assert words in status(rs)["reason"], status(rs)
    edited = before["knowledge/test/n5.md"].replace(b"[root]", b"[child]")
    after = files(rs)
    assert (
        after["knowledge/test/n5.md"] == edited
        and not (rs.store / "syntheses" / "child.md").exists()
    )
    assert after["syntheses/parent.md"] == before["syntheses/parent.md"]
    assert not list(rs.state.glob("split/*/intent.json"))


GROUP = "cd" * 16
CRASH = (
    "import os, sys\nfrom memory_cli.core import safe_io\nfrom memory_cli import mem\nold = safe_io.replace_file\n"
    "n = 0\ndef replace(*a, **kw):\n global n\n n += 1\n if n == 3: os._exit(77)\n return old(*a, **kw)\n"
    "safe_io.replace_file = replace\nsys.exit(mem.main(sys.argv[1:]))\n"
)


def pending_journal(world: irw.World) -> None:
    """A split whose apply was killed mid-write: a pending journal and the intent of its group."""
    splittable(world)
    found = world.mem("synthesis", "split", "--candidate", "s:parent#part", "child")
    proposal = json.loads(found.stdout)["proposal"]
    proposal.update(parent_text=PARENT, child_heading="Details", child_text=body_of())
    file = world.write("proposal.json", json.dumps(proposal))
    crashed = subprocess.run(
        [sys.executable, "-c", CRASH, "--root", str(world.store), "synthesis", "split", "--apply", file, "--group", GROUP],
        env=resources.child_env({**world.env, "MEM_IMPL": "python", "MEM_STORE": str(world.store)}),
        cwd=world.store,
        check=False,
    )  # fmt: skip
    assert crashed.returncode == 77
    ident = hashlib.sha1(str(world.store.resolve()).encode()).hexdigest()[:12]
    folder = world.state / "split" / ident
    jobs.private_dir(folder.parent)
    jobs.private_dir(folder)
    (folder / "intent.json").write_text(
        json.dumps({"group": GROUP, "part": "s:parent#part", "topic": "child", "digest": "x"}),
        encoding="utf-8",
    )


def test_a_pending_split_journal_is_recovered_before_a_new_split(tmp_path, tools):
    rs, _ = split_compare(
        tmp_path, tools, lambda _: (CURATOR, editor(), checker()), setup=pending_journal
    )
    found = json.loads(rs.mem("synthesis", "split", "--status").stdout)
    assert not found["pending"] and not list(rs.state.glob("split/*/intent.json"))
    assert (rs.store / "syntheses" / "child.md").exists(), log_of(rs)


def test_a_split_that_overspends_applies_nothing_and_stays_marked(tmp_path, tools):
    rs, before = split_compare(
        tmp_path, tools, lambda _: (CURATOR, editor(), {**checker(), "cost": 5.0})
    )
    found = status(rs)
    assert "split: budget spent" in found["reason"] and found["retry"] == ["split"], found
    assert files(rs)["syntheses/parent.md"] == before["syntheses/parent.md"]
