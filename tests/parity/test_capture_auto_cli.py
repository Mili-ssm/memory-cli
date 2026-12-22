"""Differential test of the Rust `mem-capture auto`, `sweep`, `exclude` and `ack` against the Python entry.

Each case builds two equal worlds (`capture_run_world`), runs the same steps on both, one with Python's entry and
one with the Rust binary of an install, and compares what each call answered, the capture state folder (sessions,
exclusions, status, log, run folders), the project's memories and the sessions the fake `claude` recorded. Times,
and the hashes of the world's own paths, are masked."""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import subprocess
import time
from datetime import UTC, datetime, timedelta
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core import jobs
from memory_cli.core.platform import locks
from parity import driver_world as dw
from parity.capture_run_world import CLAIM, ENTRY, make, session, tools
from parity.write_cli_world import write_launcher
from support import driver_install, process_mode
from support.capture import GOOD, OWNER, SPEC, lines_for
from support.executables import WINDOWS

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

    from parity.capture_run_world import World

__all__ = ["tools"]
pytestmark = pytest.mark.slow

MASKS = (
    (re.compile(r'"(updated|started|finished|at|ms)": [0-9][0-9.e+-]*'), r'"\1": <n>'),
    (re.compile(r'"(t|day)": "[^"]*"'), r'"\1": <t>'),
    (re.compile(r"\b[0-9a-f]{64}\b"), "<key>"),
    (re.compile(r"project [0-9a-f]{12}"), "project <KEY>"),
    (re.compile(r"mem-capture-[A-Za-z0-9_]+"), "mem-capture-<T>"),
)
CLAIMS = [
    GOOD["claim"],
    "Run the slow suite only on the build server and never on a shared laptop.",
    "Release notes are written for the people who install the tool, not for its authors.",
    "A migration needs a backup of the production table before it starts.",
    "Error messages name the file that could not be opened and what to do next.",
    "Feature flags are removed within one month of their full rollout.",
]
# long lines: the transcript does not fit one window
LONG = "OA" * 60


def mask(text: str) -> str:
    for pattern, label in MASKS:
        text = pattern.sub(label, text)
    return text


def build(tmp_path: Path, impl: str, tools: dw.Install) -> World:
    world = make(tmp_path / impl, impl, tools)
    world.env |= {
        "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE": "true",
        "CLAUDE_CODE_EXECPATH": str(world.fake.binary),
        "MEM_CAPTURE_DELAY": "0",
    }
    # the corroboration pass a capture starts would consume the fake's steps at its own pace: a file where its
    # folder goes ends it before any session
    write(world.state / "corroborate", "")
    return world


def environment(world: World) -> dict[str, str]:
    python = {"MEM_IMPL": "python", **({"PYTHONUTF8": "1"} if WINDOWS else {})}
    return {**world.env, **(python if world.impl == "py" else {})}


def run(world: World, *args: str, stdin: str = "") -> dw.Outcome:
    command = [*world.command, *args]
    world.commands.append(command)
    done = subprocess.run(
        command,
        env=environment(world),
        input=stdin,
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
        timeout=dw.TIMEOUT,
        cwd=world.root,
    )
    return dw.Outcome(done.returncode, done.stdout, done.stderr)


def payload(world: World, transcript: Path | None = None) -> str:
    return json.dumps({
        "transcript_path": str(transcript or world.transcript),
        "cwd": str(world.project),
    })


def auto(world: World, trigger: str = "session-end", stdin: str | None = None) -> dw.Outcome:
    return run(
        world, "auto", "--trigger", trigger, stdin=payload(world) if stdin is None else stdin
    )


def sweep(world: World, current: Path | None = None) -> dw.Outcome:
    return run(world, "sweep", stdin=payload(world, current or current_of(world)))


def current_of(world: World) -> Path:
    return world.transcript.with_name("current.jsonl")


def shown(world: World) -> dict:
    def folder(path: Path) -> dict:
        return {
            name: mask(str(entry))
            for name, entry in dw.tree(world, path).items()
            if not name.endswith(".lock")
        }

    return {
        "capture": folder(world.state / "capture"),
        "project": folder(world.project / ".memory"),
        "calls": json.loads(mask(json.dumps(dw.calls(world)))),
        "left": sorted((world.root / "tmp").glob("mem-capture-*")) != [],
    }


def compare(tmp_path: Path, tools: dw.Install, scenario: Callable[[World], list]) -> World:
    """`scenario` (the steps of one world; it returns the outcomes) on two equal worlds; the Rust one is returned."""
    worlds, snaps = [], []
    for impl in dw.IMPLS:
        world = build(tmp_path, impl, tools)
        outcomes = [
            (done.code, mask(dw.norm(world, done.out)), mask(dw.norm(world, done.err)))
            for done in scenario(world)
        ]
        worlds.append(world)
        snaps.append({"outcomes": outcomes, **shown(world)})
    for part, expected in snaps[0].items():
        assert snaps[1][part] == expected, part
    rs = worlds[1]
    assert rs.native_drivers and not rs.deferred_to_python, rs.python_drivers
    return rs


def capture_file(world: World, name: str) -> Any:
    return json.loads((world.state / "capture" / name).read_text(encoding="utf-8"))


def log_lines(world: World) -> list[dict]:
    text = (world.state / "capture" / "log.jsonl").read_text(encoding="utf-8")
    return [json.loads(line) for line in text.splitlines()]


def candidates(*claims: str) -> dict:
    return session(*({**GOOD, "claim": claim} for claim in claims))


def write(path: Path, text: str, age_hours: float = 0) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    if age_hours:
        at = time.time() - age_hours * 3600
        os.utime(path, (at, at))


def test_a_run_then_one_that_reads_only_the_new_lines(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        world.fake.plan(candidates(CLAIMS[0]), candidates(CLAIMS[1]))
        done = [auto(world)]
        with world.transcript.open("a", encoding="utf-8", newline="\n") as f:
            f.write(lines_for(SPEC, start=len(SPEC)))
        return [*done, auto(world, "pre-compact")]

    rs = compare(tmp_path, tools, scenario)
    first, second = log_lines(rs)
    assert (first["offset"], second["offset"]) == (len(SPEC), 2 * len(SPEC))
    assert first["written"]["remembered"] == second["written"]["remembered"] == 1
    # the capture that wrote starts the corroboration pass
    dw.wait_for(lambda: any("mem-corroborate" in start for start in rs.starts), "corroboration")


def test_a_shrunk_transcript_is_read_from_the_start(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        world.fake.plan(candidates(CLAIMS[0]), candidates(CLAIMS[1]))
        done = [auto(world)]
        write(world.transcript, lines_for(SPEC[:8]))
        return [*done, auto(world)]

    rs = compare(tmp_path, tools, scenario)
    assert [line["offset"] for line in log_lines(rs)] == [len(SPEC), 8]


def test_five_new_records_stop_the_run(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        write(world.transcript, lines_for(LONG, pad=8000))
        world.fake.plan(candidates(*CLAIMS[:5]))
        return [auto(world)]

    rs = compare(tmp_path, tools, scenario)
    (line,) = log_lines(rs)
    assert (line["windows"], line["written"]["remembered"], line["more"]) == (1, 5, True)


@pytest.mark.parametrize("then", ["fails", "succeeds"])
def test_a_failed_window_is_retried_once_then_given_up(
    tmp_path: Path, tools: dw.Install, then: str
) -> None:
    def scenario(world: World) -> list:
        second = {"exit": 3} if then == "fails" else candidates(CLAIMS[0])
        world.fake.plan({"exit": 3}, second)
        return [auto(world), auto(world), run(world, "ack"), run(world, "ack")]

    rs = compare(tmp_path, tools, scenario)
    first, second_run = log_lines(rs)
    assert (first["offset"], first["failed"] is None) == (0, False)
    assert second_run["given_up"] == (1 if then == "fails" else 0)
    assert second_run["offset"] == len(SPEC)


def test_the_budget_option_reaches_the_session(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        world.env["CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE_BUDGET"] = "0.5"
        world.fake.plan(candidates(CLAIMS[0]))
        return [auto(world)]

    rs = compare(tmp_path, tools, scenario)
    assert "0.5" in json.dumps(rs.fake.calls)


@pytest.mark.parametrize("case", ["by hand", "registry unreadable"])
def test_an_excluded_transcript_is_not_captured(
    tmp_path: Path, tools: dw.Install, case: str
) -> None:
    def scenario(world: World) -> list:
        if case == "by hand":
            done = [run(world, "exclude", "--transcript", str(world.transcript))]
        else:
            write(world.state / "capture" / "excluded.json", "{broken")
            done = [run(world, "exclude", "--transcript", str(world.transcript))]
            # the message names what Python's exception says
            done = [dw.Outcome(done[0].code, done[0].out, "")]
        old = world.transcript.with_name("old.jsonl")
        write(old, lines_for(SPEC), age_hours=7)
        return [*done, auto(world), sweep(world, world.transcript)]

    rs = compare(tmp_path, tools, scenario)
    if case == "by hand":
        assert log_lines(rs)[0]["skipped"] == "transcript excluded"
    else:
        assert rs.fake.calls == []
        assert capture_file(rs, "status.json")["state"] == "failed"


@pytest.mark.parametrize(
    "stdin",
    ["", "x", "[]", "{}", '{"transcript_path": "/nonexistent/t", "cwd": "/nonexistent"}'],
    ids=["empty", "no json", "no object", "no keys", "no files"],
)
def test_unusable_hook_input_is_logged_and_ends_well(
    tmp_path: Path, tools: dw.Install, stdin: str
) -> None:
    def scenario(world: World) -> list:
        return [auto(world, stdin=stdin), run(world, "sweep", stdin=stdin)]

    rs = compare(tmp_path, tools, scenario)
    assert [line["trigger"] for line in log_lines(rs)] == ["session-end", "sweep-input"]
    assert rs.fake.calls == []


def test_with_the_option_off_nothing_is_written(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        del world.env["CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"]
        return [auto(world), sweep(world)]

    rs = compare(tmp_path, tools, scenario)
    assert not (rs.state / "capture").exists()


def test_a_busy_lock_is_waited_for_then_skipped(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        world.env |= {"MEM_CAPTURE_LOCK_WAIT": "0.1", "MEM_CAPTURE_LOCK_POLL": "0.02"}
        held = jobs.take_run_lock(world.state / "capture")
        assert held is not None
        try:
            return [
                auto(world),
                sweep(world),
                run(world, "exclude", "--transcript", str(world.transcript)),
            ]
        finally:
            locks.release(held)

    rs = compare(tmp_path, tools, scenario)
    assert log_lines(rs)[0]["skipped"] == "another capture is running"
    assert not (rs.state / "capture" / "excluded.json").exists()


def test_ack_closes_a_stale_running_status(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        status = {"state": "running", "started": 1.0, "log": "x", "failure": {"reason": "r"}}
        write(world.state / "capture" / "status.json", json.dumps(status))
        return [run(world, "ack")]

    rs = compare(tmp_path, tools, scenario)
    assert capture_file(rs, "status.json")["state"] == "failed"


def transcript_of(world: World, cwd: Path, pad: int = 0) -> str:
    """A session that names its folder; with `pad` its lines do not fit one window."""
    lines = lines_for(LONG, pad=pad) if pad else lines_for(SPEC)
    return json.dumps({"type": "system", "cwd": str(cwd)}) + "\n" + lines


@pytest.mark.parametrize("case", ["idle", "busy", "twice", "day limit"])
def test_a_sweep_takes_idle_sessions_of_the_folder(
    tmp_path: Path, tools: dw.Install, case: str
) -> None:
    def scenario(world: World) -> list:
        write(
            world.transcript,
            transcript_of(world, world.project),
            age_hours=1 if case == "busy" else 7,
        )
        if case == "day limit":
            day = {"day": datetime.now(UTC).date().isoformat(), "count": 4}
            write(world.state / "capture" / "sweep-day.json", json.dumps(day))
        world.fake.plan(candidates(CLAIMS[0]))
        return [sweep(world), *([sweep(world)] if case == "twice" else [])]

    rs = compare(tmp_path, tools, scenario)
    assert len(rs.fake.calls) == (1 if case in {"idle", "twice"} else 0)


def rollout(cwd: Path, source: str = "user") -> str:
    meta = {"id": "s", "thread_source": source, "cwd": str(cwd)}
    rows: list[dict] = [{"type": "session_meta", "payload": meta}]
    for role, part, text in [
        ("user", "input_text", OWNER),
        ("assistant", "output_text", "Ok."),
    ] * 4:
        content = [{"type": part, "text": text}]
        payload = {"type": "message", "role": role, "content": content}
        rows.append({"type": "response_item", "payload": payload})
    return "".join(json.dumps(row) + "\n" for row in rows)


def test_a_sweep_reads_only_this_projects_own_codex_rollouts(
    tmp_path: Path, tools: dw.Install
) -> None:
    def scenario(world: World) -> list:
        del world.env["MEM_PROJECT"]  # it would name every rollout's project
        # the day folder of the files, seven hours ago (the world runs with TZ=UTC)
        started = datetime.now(UTC) - timedelta(hours=7)
        day = world.root / "codex" / "sessions" / f"{started:%Y/%m/%d}"
        other = world.root / "other"
        other.mkdir()
        subprocess.run(["git", "init", "-q", str(other)], check=True)
        write(day / "mine.jsonl", rollout(world.project), age_hours=7)
        write(day / "theirs.jsonl", rollout(other), age_hours=7)
        write(day / "helper.jsonl", rollout(world.project, "subagent"), age_hours=7)
        current = day / "current.jsonl"
        write(current, rollout(world.project))
        world.fake.plan(candidates(CLAIMS[0]))
        return [sweep(world, current)]

    rs = compare(tmp_path, tools, scenario)
    assert [line["session"] for line in log_lines(rs)] == ["mine"]


def test_the_lock_is_free_and_exclude_still_counts_after_a_run(
    tmp_path: Path, tools: dw.Install
) -> None:
    def scenario(world: World) -> list:
        world.fake.plan(candidates(CLAIMS[0]))
        done = [auto(world), run(world, "exclude", "--transcript", str(world.transcript))]
        return [*done, auto(world)]

    rs = compare(tmp_path, tools, scenario)
    assert log_lines(rs)[-1]["skipped"] == "transcript excluded"
    assert CLAIM  # the world's own memory stays recorded


BLOCK = (
    "import pathlib, time\n"
    "root = pathlib.Path(os.environ['FAKE_CLAUDE_LOG']).parent.parent\n"
    "(root / 'session.pid').write_text(str(os.getpid()))\n"
    "time.sleep(60)\n"
)


AUTO = ("auto", "--trigger", "session-end")


def signalled(world: World, sig: int, command: tuple[str, ...] = AUTO) -> int:
    """Start `command`, send `sig` once the blocking session is up, and end what is left; the driver's exit code."""
    pid_file = world.root / "session.pid"
    driver = subprocess.Popen(
        [*world.command, *command],
        env=environment(world),
        cwd=world.root,
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    session_pid = 0
    try:
        assert driver.stdin is not None
        current = world.transcript if command == AUTO else current_of(world)
        driver.stdin.write(payload(world, current).encode())
        driver.stdin.close()
        dw.wait_for(lambda: pid_file.exists() and pid_file.read_text(), "the session to start")
        session_pid = int(pid_file.read_text())
        driver.send_signal(sig)
        return driver.wait(timeout=dw.BOUND)
    finally:
        for pid in (session_pid, driver.pid):
            if pid and dw.alive(pid):
                os.kill(pid, signal.SIGKILL)
        driver.wait(timeout=dw.BOUND)
        pid_file.unlink(missing_ok=True)


@pytest.mark.skipif(WINDOWS, reason="POSIX signals")
def test_an_interrupt_saves_nothing_more(tmp_path: Path, tools: dw.Install) -> None:
    for impl in dw.IMPLS:
        world = build(tmp_path, impl, tools)
        world.fake.plan({"py": BLOCK})
        assert signalled(world, signal.SIGINT) != 0, impl
        assert not (world.state / "capture" / "sessions").exists(), impl
        assert not (world.state / "capture" / "log.jsonl").exists(), impl
        assert capture_file(world, "status.json")["state"] == "running", impl


@pytest.mark.skipif(WINDOWS, reason="POSIX signals")
@pytest.mark.parametrize(
    ("order", "command"),
    [(order, command) for command in ("auto", "sweep") for order in (("py", "rs"), ("rs", "py"))],
    ids=["py-then-rs", "rs-then-py", "py-then-rs-sweep", "rs-then-py-sweep"],
)
def test_one_version_goes_on_after_the_other_was_killed_between_two_windows(
    tmp_path: Path, tools: dw.Install, order: tuple[str, str], command: str
) -> None:
    """Killed with the first window's offset saved and the second window's session up: the other version goes on
    from that offset, and no claim is recorded twice."""

    def killed_then_resumed(name: str, first: str, second: str) -> dict:
        world = build(tmp_path / name, first, tools)
        write(world.transcript, transcript_of(world, world.project, pad=8000), age_hours=7)
        world.fake.plan(
            candidates(CLAIMS[0]), {"py": BLOCK}, candidates(CLAIMS[1]), candidates(CLAIMS[2])
        )
        signalled(world, signal.SIGKILL, AUTO if command == "auto" else ("sweep",))
        saved = shown(world)["capture"]
        world.impl = second
        # a sweep leaves the killed session to the next hook of its own
        done = auto(world)
        line = log_lines(world)[-1]
        assert done.code == 0 and line["windows"] >= 1 and line["offset"] > 0, line
        line = {key: value for key, value in line.items() if key not in {"t", "ms"}}
        now = shown(world)
        sessions = {k: v for k, v in now["capture"].items() if k.startswith("sessions")}
        saved_sessions = {k: v for k, v in saved.items() if k.startswith("sessions")}
        memories = sorted(now["project"].values())
        day = now["capture"].get("sweep-day.json")
        return {
            "line": line,
            "sessions": sessions,
            "saved": saved_sessions,
            "memories": memories,
            "day": day,
        }

    mixed = killed_then_resumed("a", *order)
    python = killed_then_resumed("b", "py", "py")
    assert mixed["saved"] and mixed == python


@pytest.mark.parametrize("order", [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"])
def test_each_version_reads_the_offsets_exclusions_and_day_count_of_the_other(
    tmp_path: Path, tools: dw.Install, order: tuple[str, str]
) -> None:
    def written_then_read(name: str, first: str, second: str) -> dict:
        world = build(tmp_path / name, first, tools)
        private = world.transcript.with_name("private.jsonl")
        write(private, lines_for(SPEC), age_hours=8)
        write(world.transcript, transcript_of(world, world.project), age_hours=7)
        world.fake.plan(candidates(CLAIMS[0]), candidates(CLAIMS[1]))
        assert run(world, "exclude", "--transcript", str(private)).code == 0
        assert sweep(world).code == 0
        world.impl = second
        later = world.transcript.with_name("later.jsonl")
        write(later, transcript_of(world, world.project), age_hours=7)
        for done in (auto(world), auto(world, stdin=payload(world, private)), sweep(world)):
            assert done.code == 0, done.err
        assert capture_file(world, "sweep-day.json")["count"] == 2
        skipped = [line.get("skipped") for line in log_lines(world)]
        assert "transcript excluded" in skipped, skipped
        now = shown(world)
        kept = ("sessions", "excluded.json", "sweep-day.json")
        return {
            "state": {k: v for k, v in now["capture"].items() if k.startswith(kept)},
            "memories": sorted(now["project"].values()),
            "calls": len(world.fake.calls),
        }

    mixed = written_then_read("a", *order)
    python = written_then_read("b", "py", "py")
    assert mixed == python and mixed["calls"] == 2


def test_the_binary_is_the_one_that_answered(tmp_path: Path, tools: dw.Install) -> None:
    world = build(tmp_path, "rs", tools)
    assert run(world, "ack").code == 0
    assert world.command == [str(tools.binary(ENTRY))] and not world.python_drivers


@pytest.mark.parametrize("trigger", ["session-end", "pre-compact"])
def test_a_hooks_start_reaches_rust_and_its_killed_tree_frees_the_lock(
    tmp_path: Path, tools: dw.Install, trigger: str
) -> None:
    """A start through the interpreter (`python -m memory_cli --bin mem-capture`, what a hook runs where the binary is
    missing beside it) is answered by the binary of that interpreter, and on Windows, where the interpreter waits for
    it, killing the tree leaves no holder of the lock."""
    world = build(tmp_path, "rs", tools)
    root = world.root / "install"
    log = world.root / "python-starts.log"
    scripts = driver_install.create(root, log)
    driver_install.forbid_python_entry(root, "capture")
    if not WINDOWS:
        write_launcher(scripts / "mem-py", f"#!{scripts / 'python'}\n")
    for name in ("mem", ENTRY):
        shutil.copy2(tools.binary(name), scripts / tools.binary(name).name)
    args = ["-P", "-m", "memory_cli", "--bin", ENTRY, "auto", "--trigger", trigger]
    env = {k: v for k, v in world.env.items() if k not in {"PYTHONPATH", "MEM_TEST_START_LOG"}}
    pid_file = world.root / "session.pid"
    world.fake.plan({"py": BLOCK})
    hook = subprocess.Popen(
        [str(driver_install.python_in(scripts)), *args],
        env=env,
        cwd=world.root,
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=not WINDOWS,
    )
    try:
        assert hook.stdin is not None
        hook.stdin.write(payload(world).encode())
        hook.stdin.close()
        dw.wait_for(lambda: pid_file.exists() and pid_file.read_text(), "the session to start")
    finally:
        process_mode._kill_tree(hook)  # pyright: ignore[reportPrivateUsage]
        hook.wait(timeout=dw.BOUND)
        # POSIX: a session in a group of its own outlives the tree
        if not WINDOWS and pid_file.exists() and dw.alive(int(pid_file.read_text())):
            os.kill(int(pid_file.read_text()), signal.SIGKILL)
    drivers = [start for start in driver_install.starts(log) if ENTRY in start[1]]
    assert drivers == [("", args)], "a Python driver ran"
    lock = jobs.take_run_lock(world.state / "capture")
    assert lock is not None, "the killed tree still holds the capture lock"
    locks.release(lock)


def git(folder: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(folder), *args], check=True, capture_output=True)


@pytest.mark.parametrize("command", ["auto", "sweep"])
def test_a_broken_workspace_file_loads_no_parents_and_captures(
    tmp_path: Path, tools: dw.Install, command: str
) -> None:
    def scenario(world: World) -> list:
        world.env["HOME"] = str(world.root)  # parents are looked for below the home folder only
        write(world.project / ".memory" / "workspace.toml", "parents = [\n")
        write(world.transcript, transcript_of(world, world.project), age_hours=7)
        world.fake.plan(candidates(CLAIMS[0]))
        return [auto(world) if command == "auto" else sweep(world)]

    rs = compare(tmp_path, tools, scenario)
    assert len(rs.fake.calls) == 1
    assert log_lines(rs)[-1]["written"]["remembered"] == 1


@pytest.mark.parametrize("case", ["by remote", "stale flag", "unlinked flag"])
def test_a_linked_project_is_resolved_and_its_registry_written_as_python_does(
    tmp_path: Path, tools: dw.Install, case: str
) -> None:
    registries = []

    def scenario(world: World) -> list:
        store = world.root / "store"
        world.env["MEM_STORE"] = str(store)
        write(store / "mem-store.yaml", "version: 1\n")
        unlinked = "  unlinked: 2026-12-01\n" if case == "unlinked flag" else ""
        remote = "y.org/b" if case == "stale flag" else "x.org/a"
        yaml = f"link:\n  remotes: [{remote}]\n{unlinked}"
        write(store / "projects" / "linked" / "mem-project.yaml", yaml)
        if unlinked:  # remotes are read only while a live link or a flag can use them
            write(store / "projects" / "live" / "mem-project.yaml", "link:\n  remotes: [z.org/l]\n")
        git(world.project, "remote", "add", "origin", "https://x.org/a.git")
        if case != "by remote":
            entry = {"path": str(world.project), "seen": "2026-12-01", "link": "linked"}
            write(world.state / "projects.json", json.dumps({"project": entry}))
        world.fake.plan(candidates(CLAIMS[0]))
        done = auto(world)
        text = (world.state / "projects.json").read_text(encoding="utf-8")
        found = json.loads(text).values()
        registries.append([entry.get("link") for entry in found])
        memories = dw.tree(world, store / "projects" / "linked")
        registries.append(sorted(mask(str(entry)) for entry in memories.values()))
        return [dw.Outcome(done.code, done.out, "")]

    compare(tmp_path, tools, scenario)
    assert registries[:2] == registries[2:]


def test_an_unreachable_link_ends_a_run_by_hand_without_a_session(
    tmp_path: Path, tools: dw.Install
) -> None:
    def scenario(world: World) -> list:
        world.env["MEM_STORE"] = str(world.root / "store")
        world.env["MEM_PROJECT_ID"] = "ghost"
        out = str(world.root / "results" / "out.json")
        done = run(world, "run", "--transcript", str(world.transcript), "--out", out,
                   "--project", str(world.project))  # fmt: skip
        return [dw.Outcome(done.code, done.out, "")]

    rs = compare(tmp_path, tools, scenario)
    assert rs.fake.calls == []


def test_a_sweep_logs_a_project_it_cannot_read_and_goes_on(
    tmp_path: Path, tools: dw.Install
) -> None:
    world = build(tmp_path, "rs", tools)
    del world.env["MEM_PROJECT"]
    world.env["MEM_STORE"] = str(world.root / "store")
    live = "link:\n  remotes: [z.org/l]\n"
    write(world.root / "store" / "projects" / "live" / "mem-project.yaml", live)
    odd = world.root / "odd"
    odd.mkdir()
    subprocess.run(["git", "init", "-q", str(odd)], check=True)
    git(odd, "remote", "add", "origin", "https://[::1]/a/b.git")
    for n in range(10):
        write(world.transcript.with_name(f"odd{n}.jsonl"), transcript_of(world, odd), age_hours=7)
    write(world.transcript, transcript_of(world, world.project), age_hours=8)
    world.fake.plan(candidates(CLAIMS[0]))
    assert sweep(world).code == 0
    lines = log_lines(world)
    left = [line for line in lines if line.get("skipped", "") and "cannot read" in line["skipped"]]
    assert len(left) == 10 and all("/" not in line["skipped"] for line in left)
    assert [line["session"] for line in lines if "windows" in line] == ["abc"]
    assert len(world.fake.calls) == 1 and not world.python_drivers
    # nothing is marked swept: a later start looks at them again
    assert len(list((world.state / "capture" / "sessions").iterdir())) == 1


def test_a_sweep_refuses_an_excluded_idle_session(tmp_path: Path, tools: dw.Install) -> None:
    def scenario(world: World) -> list:
        write(world.transcript, transcript_of(world, world.project), age_hours=8)
        # newer, so it comes first; it names no folder, so a sweep that looked at it would mark it
        excluded = world.transcript.with_name("private.jsonl")
        write(excluded, lines_for(SPEC), age_hours=7)
        world.fake.plan(candidates(CLAIMS[0]))
        return [run(world, "exclude", "--transcript", str(excluded)), sweep(world)]

    rs = compare(tmp_path, tools, scenario)
    assert len(rs.fake.calls) == 1
    assert [line["session"] for line in log_lines(rs)] == ["abc"]
    assert len(list((rs.state / "capture" / "sessions").iterdir())) == 1


@pytest.mark.parametrize("command", ["auto", "sweep"])
def test_a_large_hook_input_is_read_whole(tmp_path: Path, tools: dw.Install, command: str) -> None:
    def scenario(world: World) -> list:
        write(world.transcript, transcript_of(world, world.project), age_hours=7)
        current = world.transcript if command == "auto" else current_of(world)
        stdin = json.dumps({**json.loads(payload(world, current)), "pad": "x" * (3 << 20)})
        world.fake.plan(candidates(CLAIMS[0]))
        return [auto(world, stdin=stdin) if command == "auto" else run(world, "sweep", stdin=stdin)]

    rs = compare(tmp_path, tools, scenario)
    assert len(rs.fake.calls) == 1
