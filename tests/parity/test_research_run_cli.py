"""Differential test of the Rust `mem-research` (the command line, `--dry-run`, and `--depth memory` whole) against the
Python entry.

Each case starts the Rust binary as a process in an install of its own and Python's entry on an equal store, with the
fake `claude` answering the same plan, then compares
the exit code, both streams, the run folder (every file, byte for byte, with the clock, the hash of the store path and
the seconds of a session masked) and every call the fake recorded (arguments, environment, folder, settings). Every
native case proves with `ran_natively` that the binary answered. Where Rust is meant to differ, the case says so: the
notice of a gate that checked no terms, and the escape of a control character in what a model or `mem` wrote."""

from __future__ import annotations

import os
import signal
import subprocess
import time
from dataclasses import replace
from typing import TYPE_CHECKING, NamedTuple

import pytest
from parity import driver_world as dw
from parity import research_run_world as rw
from parity.research_run_world import (
    NOTICE,
    assert_answered_by_rust,
    assert_same,
    compare,
    without_notice,
)
from support import process_mode
from support.executables import WINDOWS

if TYPE_CHECKING:
    from pathlib import Path

pytestmark = pytest.mark.slow

SECRET = "ghp_" + "a" * 36  # built from parts: obviously fake


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("research-run-tools"), entries=(rw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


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
    # a value that is no positive number is refused by the binary (mem/tests/driver_budget.rs)
    for budget, shown in [("1e1", "10.00"), (" 0.3 ", "0.30")]:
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


def temp_env(folder: Path) -> dict[str, str]:
    folder.mkdir()
    return {name: str(folder) for name in ("TMPDIR", "TMP", "TEMP")}


def test_self_check_passes_as_python_does_and_leaves_nothing_behind(tmp_path, tools):
    """No model, no network: the last line and the exit code are Python's, the temporary folder is empty again and
    nothing of the caller's is written."""
    py, rs = rw.both(tmp_path, tools)
    outs = [each.run("--self-check", env=temp_env(each.root / "tmp")) for each in (py, rs)]
    assert [(o.code, o.out.splitlines()[-1], o.err) for o in outs] == [
        (0, "self-check passed", "")
    ] * 2
    assert not list((rs.root / "tmp").iterdir()) and rs.fake.calls == []
    assert rs.run_folders() == [] and not list(rs.state.glob("research*"))
    assert_answered_by_rust(py, rs)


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
    assert "Stopped: cannot start claude: " in outs[1].out
    if not WINDOWS:  # Windows names no file in a failed start, in either version
        assert "no-claude" in outs[1].out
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
        "open('vars.txt', 'w').write(' '.join(sorted(k for k in os.environ if k.startswith(('MEM_', 'CLAUDE_'))"
        f" and k not in {tuple(rw.FLAGS)!r})))"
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
    assert pair.rs.fake.calls[0]["env"].keys() <= {"HOME", *rw.FLAGS}


def test_text_a_model_wrote_is_one_escaped_line_under_a_label(tmp_path, tools):
    """Wanted difference from Python, which prints the text as it is: Rust shows each control character, invisible
    one and bidirectional one as an escape, in the report, the report file and the log, on one line (a model cannot
    move the cursor, hide a word or add a line that looks like the tool's own), under a label that says the text is
    data. The whole answer is kept, escaped, in `answers.txt`."""
    answer = "clean\x1b[2Jtext\x07more\n(second line) zero\u200bwidth tag\U000e0041 end"
    py, rs = rw.both(tmp_path, tools)
    outs = []
    for each in (py, rs):
        each.fake.plan(rw.need(answer=answer))
        outs.append(each.ask("--depth", "memory"))
    assert outs[0].code == outs[1].code == 0
    assert "\x1b" in outs[0].out and "\u200b" in outs[0].out and rw.LABEL not in outs[0].out
    shown = "  clean\\x1b[2Jtext\\x07more (second line) zero\\u200bwidth tag\\U000e0041 end\n"
    folder = rs.run_folders()[0]
    for text in (outs[1].out, (folder / "report.txt").read_text(encoding="utf-8")):
        assert f"{rw.LABEL}\nFrom memory" in text and shown in text
        assert not {"\x1b", "\x07", "\u200b", "\U000e0041"} & set(text)
    assert shown.strip() in (folder / "answers.txt").read_text(encoding="utf-8").replace(
        "more\n(second", "more (second"
    )
    assert_answered_by_rust(py, rs)


def test_a_long_answer_is_cut_with_a_mark_and_kept_whole_in_the_run_folder(tmp_path, tools):
    """A cut of the memory answer is never silent: `…` ends the line and `answers.txt` holds all of it."""
    py, rs = rw.both(tmp_path, tools)
    short = (
        "A fair answer of a few sentences (alpha). " * 30
    )  # about 1,260 characters: under the cap
    long = "word " * 400 + "THE-END"
    ended = []
    for text in (short, long):
        for each in (py, rs):
            each.fake.count_file.unlink(missing_ok=True)
            each.fake.plan(rw.need(answer=text))
        before = set(rs.run_folders())
        outs = [each.ask("--depth", "memory") for each in (py, rs)]
        assert outs[0].code == outs[1].code == 0
        (folder,) = set(rs.run_folders()) - before
        ended.append((outs[1].out, (folder / "answers.txt").read_text(encoding="utf-8")))
    assert short.strip() in ended[0][0] and "…" not in ended[0][0]
    assert "…" in ended[1][0] and "THE-END" not in ended[1][0]
    assert "THE-END" in ended[1][1]


# ---- the interrupt ----

SESSION_PID = "session.pid"


def sleeping(each: rw.World) -> dict:
    """A session that records its pid at the root of its world (its own folder is not fixed) and sleeps."""
    path = each.root / SESSION_PID
    return {"py": f"import time\nopen({str(path)!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)"}


def session_pid(each: rw.World) -> int:
    path = each.root / SESSION_PID
    return int(path.read_text(encoding="utf-8") or 0) if path.exists() else 0


class Interrupted(NamedTuple):
    code: int
    session_gone: bool
    err: str
    left: dict


def interrupted_run(each: rw.World, sig: int) -> Interrupted:
    each.fake.plan(default=sleeping(each))
    args = (rw.QUESTION, "--depth", "memory", "--store", str(each.store))
    ended, cleanup = dw.signal_run(
        each, (*args, "--claude", str(each.fake.binary)), sig, lambda: session_pid(each)
    )
    try:
        status = each.status()
        left = {
            "status": {key: status.get(key) for key in ("state", "cost", "reason", "depth")},
            "files": sorted(
                found.relative_to(each.runs).as_posix().split("/", 1)[1]
                for found in each.runs.glob("*/**/*")
                if found.is_file()
            ),
        }
    finally:
        err = cleanup()
    return Interrupted(ended.code, ended.session_gone, err, left)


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


def killed_midway(each: rw.World) -> tuple[Path, int]:
    """A run of `each`'s version killed with its whole tree (what a hook's cleanup does, `taskkill /T /F` on Windows)
    while its session sleeps: the run folder it left and the session's pid."""
    each.fake.plan(default=sleeping(each))
    driver = subprocess.Popen(
        [
            *each.command,
            rw.QUESTION,
            *("--depth", "memory", "--store", str(each.store)),
            *("--claude", str(each.fake.binary)),
        ],
        env={**each.env, **({"MEM_IMPL": "python"} if each.impl == "py" else {})},
        cwd=each.root,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=os.name != "nt",
    )
    session = 0
    try:
        dw.wait_for(lambda: session_pid(each), "the session to start")
        session = session_pid(each)
    finally:
        process_mode._kill_tree(driver)  # pyright: ignore[reportPrivateUsage]
        driver.wait(timeout=dw.BOUND)
    if os.name != "nt" and dw.alive(session):  # a session in a group of its own outlives the driver
        os.kill(session, signal.SIGKILL)
    (folder,) = each.run_folders()
    return folder, session


@pytest.mark.parametrize(
    ("first", "second"), [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"]
)
def test_a_run_killed_with_its_tree_by_one_version_does_not_stop_the_next_run_of_the_other(
    tmp_path, tools, first, second
):
    """The state the two versions share: the runs folder of the store (one folder per run, named by its second and
    pid: the killed one is left as it was and nothing collides). No lock outlives a killed tree."""
    world = rw.make(tmp_path / "cross", "py", tools)
    old, _ = killed_midway(replace(world, impl=first))
    left = {path.name: path.read_bytes() for path in old.rglob("*") if path.is_file()}
    world.fake.count_file.unlink(missing_ok=True)
    world.fake.plan(rw.need(answer="It does (alpha)."))
    out = replace(world, impl=second).ask("--depth", "memory")
    assert out.code == 0 and "It does (alpha)." in out.out
    assert len(world.run_folders()) == 2
    assert {path.name: path.read_bytes() for path in old.rglob("*") if path.is_file()} == left
    assert not list(world.state.rglob("*.lock"))
