"""Differential test of the Rust `mem-research` (the command line, `--dry-run`, and `--depth memory` whole) against the
Python entry.

The Rust binary is not registered yet (`process_mode.UNROUTED_BINARIES`): each case starts it as a process in an
install of its own and Python's entry on an equal store, with the fake `claude` answering the same plan, then compares
the exit code, both streams, the run folder (every file, byte for byte, with the clock, the hash of the store path and
the seconds of a session masked) and every call the fake recorded (arguments, environment, folder, settings). Every
native case proves with `ran_natively` that the binary answered. Where Rust is meant to differ, the case says so: the
notice of a gate that checked no terms, and the escape of a control character in what a model or `mem` wrote. What
this half does not serve (`contrast`, `deep`, `--self-check`) is refused with a message and no write.
"""

from __future__ import annotations

import os
import signal
import subprocess
import time
from typing import TYPE_CHECKING, NamedTuple

import pytest
from parity import driver_world as dw
from parity import research_run_world as rw
from support import process_mode
from support.executables import WINDOWS

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

NOTICE = "no forbidden terms (no list, or none in it)"
SECRET = "ghp_" + "a" * 36  # built from parts: obviously fake
BOUND = 30.0


class Pair(NamedTuple):
    py: rw.World
    rs: rw.World
    py_out: dw.Outcome
    rs_out: dw.Outcome
    py_snap: dict
    rs_snap: dict


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("research-run-tools"), entries=(rw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


def assert_same(py_snap: dict, rs_snap: dict) -> None:
    for part, py_part in py_snap.items():
        rs_part = rs_snap[part]
        if isinstance(py_part, dict):
            for name in sorted(py_part.keys() | rs_part.keys()):
                assert py_part.get(name) == rs_part.get(name), f"{part}: {name}"
        assert py_part == rs_part, (part, py_part, rs_part)


def assert_answered_by_rust(py: rw.World, rs: rw.World) -> None:
    """The Rust binary answered the Rust world and no Python driver ran in it, while the Python world did start its
    Python driver: the log of Python starts works, so an empty one in the Rust world means no hand-over."""
    assert py.python_drivers, "the log of Python starts shows no Python driver in the Python world"
    assert rs.native_drivers and not rs.deferred_to_python
    if rs.fake.calls or rs.starts:
        assert dw.ran_natively(rs)


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    steps: tuple[dict, ...] = (),
    default: dict | None = None,
    question: str | None = rw.QUESTION,
    setup: Callable[[rw.World], None] | None = None,
    env: dict[str, str] | Callable[[rw.World], dict[str, str]] | None = None,
    stderr: Callable[[str], str] = str,
    outcome_only: bool = False,
) -> Pair:
    """One run on two identical worlds; the whole snapshot of each must be equal (the Rust stderr is passed through
    `stderr` first, for the lines Rust adds on purpose), and the Rust side must have been answered by the binary."""
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        if setup is not None:
            setup(each)
        each.fake.plan(*steps, default=default)
        outs.append(each.ask(*args, question=question, env=env(each) if callable(env) else env))
    py_snap, rs_snap = rw.snapshot(py, outs[0]), rw.snapshot(rs, outs[1])
    if outcome_only:
        py_snap, rs_snap = ({"outcome": each["outcome"]} for each in (py_snap, rs_snap))
    code, out, err = rs_snap["outcome"]
    rs_snap["outcome"] = (code, out, stderr(err))
    assert_same(py_snap, rs_snap)
    assert_answered_by_rust(py, rs)
    return Pair(py, rs, outs[0], outs[1], py_snap, rs_snap)


def without_notice(err: str) -> str:
    """The Rust stderr of a dry run or a run with a web step, less the notice Python does not print."""
    assert NOTICE in err
    return "\n".join(line for line in err.splitlines() if NOTICE not in line)


# ---- the command line and --dry-run ----


@pytest.mark.parametrize(
    ("depth", "line"),
    [
        ("memory", "depth: memory; budget: 0.25 USD; time limit: 3 min; pages: 0; "),
        ("contrast", "depth: contrast; budget: 0.50 USD; time limit: 5 min; pages: 5; "),
        ("deep", "depth: deep; budget: 2.00 USD; time limit: 9 min; pages: 15; "),
    ],
)
def test_a_dry_run_says_what_would_start_for_each_depth(tmp_path, tools, depth, line):
    pair = compare(
        tmp_path,
        tools,
        "--dry-run",
        "--depth",
        depth,
        stderr=(lambda err: err) if depth == "memory" else without_notice,
    )
    assert pair.rs_out.code == 0 and line in pair.rs_out.out and "would start" in pair.rs_out.out
    assert pair.rs.run_folders() == [] and pair.rs.fake.calls == []
    assert (NOTICE in pair.rs_out.err) is (depth != "memory")


def test_a_dry_run_reads_the_budget_the_way_python_reads_a_float(tmp_path, tools):
    for budget, shown in [
        ("1e1", "10.00"),
        (" 0.3 ", "0.30"),
        ("-1", "0.50"),
        ("x", "0.50"),
        ("nan", "0.50"),
    ]:
        pair = compare(
            tmp_path / budget.strip().replace(".", "_"),
            tools,
            "--dry-run",
            "--budget",
            budget,
            stderr=without_notice,
        )
        assert f"budget: {shown} USD" in pair.rs_out.out, budget


def test_the_depth_default_comes_from_the_environment(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--dry-run",
        env={"MEM_RESEARCH_DEPTH": "memory"},
        stderr=lambda err: err,
    )
    assert "depth: memory;" in pair.rs_out.out


def test_a_question_with_a_secret_stops_a_dry_run_with_a_web_step(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--dry-run",
        question=f"Does the token {SECRET} still work?",
        stderr=lambda err: err,
    )
    assert "would stop: the question looks like a secret (" in pair.rs_out.out
    assert SECRET not in pair.rs_out.out


def test_a_question_with_a_term_of_the_owners_list_stops_a_dry_run(tmp_path, tools):
    def terms(each: rw.World) -> None:
        folder = each.root / "cfg" / "agent-memory"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "forbidden-terms").write_text("Zorbco\n", encoding="utf-8", newline="\n")

    pair = compare(
        tmp_path,
        tools,
        "--dry-run",
        question="What does Zorbco ship?",
        setup=terms,
    )
    assert "would stop: the question contains a forbidden term" in pair.rs_out.out
    assert NOTICE not in pair.rs_out.err  # the list has a term: the gate checked it


def test_an_unreadable_list_stops_a_dry_run_and_the_memory_depth_does_not_ask(tmp_path, tools):
    """The list is a folder. The reason's words differ (Python adds the OS error); the verdict is the same."""

    def broken(each: rw.World) -> None:
        found = each.root / "cfg" / "agent-memory" / "forbidden-terms"
        found.unlink(missing_ok=True)
        found.mkdir(parents=True)

    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        broken(each)
        outs.append(each.ask("--dry-run"))
    assert all(
        out.code == 0 and "would stop: forbidden-terms list unreadable" in out.out for out in outs
    )
    assert_answered_by_rust(py, rs)
    memory = [each.ask("--dry-run", "--depth", "memory") for each in (py, rs)]
    assert memory[0] == memory[1] or memory[0].out.replace(str(py.root), "") == memory[
        1
    ].out.replace(str(rs.root), "")
    assert all("would start" in out.out for out in memory)


@pytest.mark.parametrize("args", [["--dry-run"], ["--depth", "memory"], []])
@pytest.mark.parametrize("question", [None, "   "])
def test_no_question_is_refused_with_no_write(tmp_path, tools, args, question):
    """Python also prints argparse's usage; the message and the exit code are the same."""
    py, rs = rw.both(tmp_path, tools)
    outs = [each.ask(*args, question=question) for each in (py, rs)]
    assert outs[0].code == outs[1].code == 2 and not outs[0].out and not outs[1].out
    assert all("a question is required" in out.err for out in outs)
    assert not list(rs.state.glob("research*")) and rs.fake.calls == []
    assert_answered_by_rust(py, rs)


def test_no_store_is_refused_with_no_write(tmp_path, tools):
    py, rs = rw.both(tmp_path, tools)
    outs = [
        each.run(rw.QUESTION, "--store", str(each.root / "nowhere"), "--depth", "memory")
        for each in (py, rs)
    ]
    assert outs[0].code == outs[1].code == 2 and not outs[0].out and not outs[1].out
    assert all("no store at" in out.err and "nowhere" in out.err for out in outs)
    assert not any(each.state.exists() and list(each.state.glob("research*")) for each in (py, rs))
    assert_answered_by_rust(py, rs)


@pytest.mark.parametrize(
    "args", [["--depth", "contrast"], ["--depth", "deep"], [], ["--self-check"]]
)
def test_what_this_build_does_not_serve_is_refused_with_no_write(tmp_path, tools, args):
    _, rs = rw.both(tmp_path, tools)
    out = rs.ask(*args)
    assert out.code == 2 and not out.out and "not served by this build yet" in out.err
    assert rs.run_folders() == [] and rs.fake.calls == [] and not list(rs.state.glob("research*"))
    assert rs.native_drivers and not rs.deferred_to_python


@pytest.mark.parametrize("args", [["--bogus"], ["--depth", "x"], ["--runner", "other"], ["a", "b"]])
def test_a_bad_option_ends_with_exit_2_naming_it(tmp_path, tools, args):
    py, rs = rw.both(tmp_path, tools)
    outs = [each.run(*args) for each in (py, rs)]
    assert outs[0].code == outs[1].code == 2 and not outs[1].out
    assert args[-1] in outs[1].err
    assert_answered_by_rust(py, rs)


def test_the_codex_runner_is_refused(tmp_path, tools):
    py, rs = rw.both(tmp_path, tools)
    outs = [each.run(rw.QUESTION, "--runner", "codex") for each in (py, rs)]
    assert outs[0].code == outs[1].code == 2 and not outs[1].out
    assert all("mem-research" in out.err for out in outs)
    assert_answered_by_rust(py, rs)


def test_no_claude_binary_is_refused_after_the_store_check(tmp_path, tools):
    py, rs = rw.both(tmp_path, tools)
    outs = [
        each.run(rw.QUESTION, "--depth", "memory", "--store", str(each.store), "--claude", "")
        for each in (py, rs)
    ]
    assert outs[0].code == outs[1].code == 2
    assert all("no claude binary" in out.err for out in outs)
    assert not list(rs.state.glob("research*"))
    assert_answered_by_rust(py, rs)


# ---- --depth memory, whole ----


def test_the_memory_depth_runs_from_start_to_report(tmp_path, tools):
    pair = compare(
        tmp_path, tools, "--depth", "memory", steps=(rw.need(contrast=["attention-note"]),)
    )
    out = pair.rs_out
    assert out.code == 0 and len(pair.rs.fake.calls) == 1
    assert "From memory (covers the question: yes)\n  It does (alpha)." in out.out
    assert f"Run folder: {pair.rs.run_folders()[0]}" in out.out
    folder = pair.rs.run_folders()[0]
    assert (folder / "report.txt").read_text(encoding="utf-8") == out.out.removesuffix("\n")
    status = pair.rs.status()
    assert (
        status["state"] == "ok"
        and status["depth"] == "memory"
        and status["budget"] == pytest.approx(0.25)
    )
    assert [s["step"] for s in status["sessions"]] == ["memory-1"]
    results = (folder / "memory-1" / "work" / "results.txt").read_text(encoding="utf-8")
    assert "## search: How does attention replace recurrence?" in results and "## show: " in results
    assert dw.ran_natively(pair.rs) and not dw.ran_natively(pair.py)


def test_more_searches_run_once_each_as_one_argument_and_there_is_no_third_round(tmp_path, tools):
    asked = ["alpha beta", "  alpha   beta ", "gamma -x 'q'", "?!", "delta", "epsilon"]
    pair = compare(
        tmp_path,
        tools,
        "--depth",
        "memory",
        steps=(rw.need(more=asked), rw.need(more=["never run"], answer="Second.")),
    )
    folder = pair.rs.run_folders()[0]
    assert len(pair.rs.fake.calls) == 2 and not (folder / "memory-3").exists()
    second = (folder / "memory-2" / "work" / "results.txt").read_text(encoding="utf-8")
    heads = [line for line in second.splitlines() if line.startswith("## search: ")]
    assert heads == [
        f"## search: {rw.QUESTION}",
        "## search: alpha beta",
        "## search: gamma -x 'q'",
        "## search: delta",
    ]
    assert "never run" not in second and "Second." in pair.rs_out.out


@pytest.mark.parametrize(
    ("step", "said"),
    [
        ({"result": "ok"}, "the memory session wrote no valid need.json"),
        (
            {"write": {"need.json": "{"}, "result": "ok"},
            "the memory session wrote no valid need.json",
        ),
        (
            {"write": {"need.json": "[]"}, "result": "ok"},
            "need.json lacks an answer or a covers flag",
        ),
        (
            {"write": {"need.json": '{"answer": 1, "covers": true}'}},
            "need.json lacks an answer or a covers flag",
        ),
        (
            {"write": {"need.json": '{"answer": "x", "covers": 1}'}},
            "need.json lacks an answer or a covers flag",
        ),
    ],
)
def test_a_need_file_that_is_missing_or_of_a_wrong_shape_stops_the_run(tmp_path, tools, step, said):
    pair = compare(tmp_path, tools, "--depth", "memory", steps=(step,))
    assert pair.rs_out.code == 0 and f"Stopped: {said}" in pair.rs_out.out
    assert "(the memory step did not finish)" in pair.rs_out.out
    assert pair.rs.status()["state"] == "stopped"


@pytest.mark.parametrize(
    ("step", "said"),
    [
        (
            {"error": True, "result": "it   broke\nbadly"},
            "the memory-1 session failed: it broke badly",
        ),
        ({"silent": True}, "a session ended without a cost report"),
        ({"exit": 3}, "a session ended without a cost report"),
        ({"stderr": "boom", "silent": True}, "a session ended without a cost report"),
    ],
)
def test_a_session_that_fails_or_reports_nothing_stops_the_run(tmp_path, tools, step, said):
    pair = compare(tmp_path, tools, "--depth", "memory", steps=(step,))
    assert pair.rs_out.code == 0 and f"Stopped: {said}" in pair.rs_out.out
    assert pair.rs.status()["state"] == "stopped" and pair.rs.status()["reason"] == said


def test_a_claude_that_cannot_start_stops_the_run_with_the_os_error(tmp_path, tools):
    py, rs = rw.both(tmp_path, tools)
    outs = [
        each.run(
            rw.QUESTION,
            "--depth",
            "memory",
            "--store",
            str(each.store),
            "--claude",
            str(each.root / "no-claude"),
        )
        for each in (py, rs)
    ]
    assert outs[0].code == outs[1].code == 0
    assert "Stopped: cannot start claude: " in outs[1].out and "no-claude" in outs[1].out
    assert_same(rw.snapshot(py, outs[0]), rw.snapshot(rs, outs[1]))
    assert_answered_by_rust(py, rs)


def test_a_budget_that_is_passed_stops_the_next_session(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--depth",
        "memory",
        "--budget",
        "0.02",
        steps=(rw.need(more=["more"], cost=0.03),),
    )
    assert "Stopped: budget spent (0.03 of 0.02 USD)" in pair.rs_out.out
    assert len(pair.rs.fake.calls) == 1
    assert "--max-budget-usd" in pair.rs.fake.argvs[0]


def test_old_runs_are_pruned_and_recent_ones_kept(tmp_path, tools):
    def seed(each: rw.World) -> None:
        for name, age in (("20200101-000000-1", 40 * 86400), ("20990101-000000-2", 86400)):
            folder = each.runs / name
            folder.mkdir(parents=True)
            (folder / "report.txt").write_text(name, encoding="utf-8", newline="\n")
            stamp = time.time() - age
            os.utime(folder, (stamp, stamp))

    pair = compare(tmp_path, tools, "--depth", "memory", steps=(rw.need(),), setup=seed)
    names = sorted(folder.name for folder in pair.rs.run_folders())
    assert "20200101-000000-1" not in names and "20990101-000000-2" in names and len(names) == 2


def test_the_environment_of_the_sessions_has_no_mem_or_plugin_variable_and_no_mem_on_its_path(
    tmp_path, tools
):
    def with_mem_folder(each: rw.World) -> None:
        folder = each.root / "withmem"
        folder.mkdir()
        (folder / ("mem.exe" if WINDOWS else "mem")).write_text("x", encoding="utf-8")
        if not WINDOWS:
            (folder / "mem").chmod(0o755)

    record = rw.need(
        py="open('path.txt', 'w').write(os.environ['PATH'])\n"
        "open('vars.txt', 'w').write(' '.join(sorted(k for k in os.environ if k.startswith(('MEM_', 'CLAUDE_')))))"
    )

    def env(each: rw.World) -> dict[str, str]:
        path = os.pathsep.join([str(each.root / "withmem"), os.environ.get("PATH", "")])
        return {
            "PATH": path,
            "MEM_FOO": "1",
            "CLAUDE_PLUGIN_ROOT": "/plugin",
            "CLAUDE_PLUGIN_OPTION_X": "y",
            "CLAUDE_PID": "1",
            "CLAUDE_ENV_FILE": "/env",
        }

    pair = compare(
        tmp_path, tools, "--depth", "memory", steps=(record,), setup=with_mem_folder, env=env
    )
    work = pair.rs.run_folders()[0] / "memory-1" / "work"
    assert not (work / "vars.txt").read_text(encoding="utf-8")
    assert "withmem" not in (work / "path.txt").read_text(encoding="utf-8")
    assert pair.rs.fake.calls[0]["env"].keys() <= {"HOME"}


def test_a_control_character_a_model_wrote_is_shown_escaped(tmp_path, tools):
    """Wanted difference from Python, which prints the text as it is: Rust shows each control character but a line
    feed and a tab as an escape, in the report, the report file and the log, so a model cannot move the cursor."""
    step = rw.need(answer="clean\x1b[2Jtext\x07more\n(second line)")
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        each.fake.plan(step)
        outs.append(each.ask("--depth", "memory"))
    assert outs[0].code == outs[1].code == 0
    assert "\x1b" in outs[0].out and "\x07" in outs[0].out
    assert "\x1b" not in outs[1].out and "\x07" not in outs[1].out
    assert "  clean\\x1b[2Jtext\\x07more\n(second line)" in outs[1].out.replace(
        "\n  (second", "\n(second"
    )
    report = (rs.run_folders()[0] / "report.txt").read_text(encoding="utf-8")
    assert "\x1b" not in report and "\\x1b" in report
    assert_answered_by_rust(py, rs)


# ---- the interrupt ----

SESSION_PID = "session.pid"
SLEEPING = {
    "py": f"import time\nopen({SESSION_PID!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)"
}


def alive(pid: int) -> bool:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def session_pid(each: rw.World) -> int:
    for found in each.runs.glob(f"*/memory-1/work/{SESSION_PID}"):
        if text := found.read_text(encoding="utf-8"):
            return int(text)
    return 0


def wait_for(condition: Callable[[], object], what: str) -> None:
    end = time.monotonic() + BOUND
    while not condition():
        assert time.monotonic() < end, f"timed out waiting for {what}"
        time.sleep(0.05)


class Interrupted(NamedTuple):
    code: int
    session_gone: bool
    err: str
    left: dict


def interrupted_run(each: rw.World, sig: int) -> Interrupted:
    each.fake.plan(default=SLEEPING)
    command = [
        *each.command,
        rw.QUESTION,
        "--depth",
        "memory",
        "--store",
        str(each.store),
        "--claude",
        str(each.fake.binary),
    ]
    env = {**each.env, **({"MEM_IMPL": "python"} if each.impl == "py" else {})}
    driver = subprocess.Popen(
        command, env=env, cwd=each.root, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    session = 0
    try:
        wait_for(lambda: session_pid(each), "the session to start")
        session = session_pid(each)
        driver.send_signal(sig)
        code = driver.wait(timeout=BOUND)
        gone = not alive(session)
        status = each.status()
        left = {
            "status": {key: status.get(key) for key in ("state", "cost", "reason", "depth")},
            "files": sorted(
                found.relative_to(each.runs).as_posix().split("/", 1)[1]
                for found in each.runs.glob("*/**/*")
                if found.is_file() and found.name != SESSION_PID
            ),
        }
        return Interrupted(code, gone, driver.stderr.read() if driver.stderr else "", left)
    finally:
        for pid in (session, driver.pid):
            if pid and alive(pid):
                os.kill(pid, signal.SIGKILL)
        driver.communicate(timeout=BOUND)


@pytest.mark.skipif(WINDOWS, reason="a POSIX signal")
@pytest.mark.parametrize(("name", "code"), [("SIGINT", 130), ("SIGTERM", 143), ("SIGHUP", 129)])
def test_an_interrupted_run_kills_its_session_and_leaves_pythons_state(tmp_path, tools, name, code):
    """The session is gone, the status stays `running`, there is no report and no session log (Python's
    `KeyboardInterrupt` is no `Exception`). Python ends by the signal, Rust by exit code and one line. Python dies at
    once on SIGTERM and SIGHUP and leaves its session running, so only SIGINT is compared with it."""
    py, rs = rw.both(tmp_path, tools)
    sig = getattr(signal, name)
    ended_rs = interrupted_run(rs, sig)
    assert (ended_rs.code, ended_rs.session_gone) == (code, True)
    assert ended_rs.left["status"]["state"] == "running" and rs.fake.argvs
    assert f"interrupted by {name}" in ended_rs.err
    assert "report.txt" not in "".join(ended_rs.left["files"])
    if name == "SIGINT":
        ended_py = interrupted_run(py, sig)
        assert ended_py.session_gone and ended_py.code in {130, -signal.SIGINT}
        assert ended_rs.left == ended_py.left
