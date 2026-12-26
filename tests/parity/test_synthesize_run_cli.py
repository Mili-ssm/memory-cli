"""Differential test of the Rust `mem-synthesize` (topics, `--no-references`) against the Python entry.

Each case starts the Rust binary as a process in an install of its own and Python's entry on an equal store, with the fake `claude` answering the same plan, then compares
the exit code, both streams, the run folder (every file, byte for byte, with the clock masked), the store (the git
objects aside), its history and every call the fake recorded (arguments, environment, folder, settings). Every
native case proves with `ran_natively` that the binary answered. `--self-check` is answered by the binary, with Python's last line and exit code.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
from dataclasses import replace
from typing import TYPE_CHECKING

import pytest
from memory_cli.synthesize import cli
from parity import driver_world as dw
from parity import synthesize_run_world as sw
from parity.synthesize_run_world import Pair, assert_answered_by_rust, compare
from support import process_mode
from support.executables import WINDOWS

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence
    from pathlib import Path

pytestmark = pytest.mark.slow


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("synthesize-run-tools"), entries=(sw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


def compare_run(
    tmp_path: Path,
    tools: dw.Install,
    args: Callable[[sw.World], Sequence[str]],
    said: tuple[str, ...],
    *,
    same_err: bool = True,
) -> Pair:
    """A refused start on two worlds: the same exit code, the same stdout, `said` on both stderr (the same text,
    unless `same_err` is false, where Python prints its own usage), nothing written, and the Rust binary answered."""
    py, rs = sw.both(tmp_path, tools)
    outs = [each.run(*args(each)) for each in (py, rs)]
    assert outs[0].code == outs[1].code == 2 and not outs[0].out and not outs[1].out
    assert all(text in out.err for text in said for out in outs)
    if same_err:
        masked = [
            o.err.replace(str(each.root), "<root>") for o, each in zip(outs, (py, rs), strict=True)
        ]
        assert masked[0] == masked[1]
    assert not list(rs.state.glob("synthesize-*")) and rs.fake.calls == []
    assert_answered_by_rust(py, rs)
    return Pair(py, rs, outs[0], outs[1], {})


def table_rows(pair: Pair) -> list[list[str]]:
    lines = pair.rs_out.out.splitlines()
    start = next(n for n, line in enumerate(lines) if line.startswith("topic"))
    return [line.split(None, 11) for line in lines[start + 1 : -1]]


def test_a_topic_written_at_first_try(tmp_path, tools):
    pair = compare(tmp_path, tools, "--topic", "demo", steps=[sw.writer(), sw.checker()])
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 2
    assert dw.ran_natively(pair.rs) and not dw.ran_natively(pair.py)
    assert (pair.rs.store / "syntheses" / "demo.md").is_file()
    assert table_rows(pair)[0][:2] == ["demo", "2"] and table_rows(pair)[0][-1] == "ok"
    assert "mem-synthesize: after demo" in pair.rs.history()[0]


def test_the_plugin_folder_and_the_skill_reach_the_session(tmp_path, tools):
    def plugin(each: sw.World) -> None:
        (each.root / "plugin" / "hooks").mkdir(parents=True)

    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[sw.writer(), sw.checker()],
        setup=plugin,
        env=lambda each: {"MEM_PLUGIN_ROOT": str(each.root / "plugin")},
    )
    assert "--plugin-dir" in pair.rs.fake.argvs[0]


def test_the_check_finds_a_problem_and_the_fixer_repairs_it(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[
            sw.writer(),
            sw.checker(sw.ONE_CLAIM),
            sw.fixer(),
            sw.checker("COUNTS: checked=1 unsupported=0\n", "report-2.md"),
        ],
    )
    row = table_rows(pair)[0]
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 4
    assert row[:6] == ["demo", "2", "0", "1", "0", "0"], row
    assert "Cut." in (pair.rs.store / "syntheses" / "demo.md").read_text(encoding="utf-8")


def test_a_claim_that_survives_is_deleted_by_the_last_pass(tmp_path, tools):
    still = "alpha | Cut | unsupported | n | x\nCOUNTS: checked=1 unsupported=1\n"
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[
            sw.writer(),
            sw.checker(sw.ONE_CLAIM),
            sw.fixer(),
            sw.checker(still, "report-2.md"),
            sw.fixer(),
        ],
    )
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 5
    assert table_rows(pair)[0][3:5] == ["0", "1"]


def test_a_fixer_that_edits_outside_its_scope_is_put_back(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[
            sw.writer(),
            sw.checker(sw.ONE_CLAIM),
            sw.fixer(also_beta=True),
            sw.checker("COUNTS: checked=1 unsupported=0\n", "report-2.md"),
        ],
    )
    text = (pair.rs.store / "syntheses" / "demo.md").read_text(encoding="utf-8")
    assert "Beta text one." in text and "Beta CHANGED." not in text and "Cut." in text
    assert table_rows(pair)[0][5] == "1"
    assert 'scope_violations": ["beta"]' in "".join(
        f.read_text(encoding="utf-8") for f in pair.rs.state.glob("synthesize-*/log.txt")
    )


def test_a_note_the_writer_names_is_attached(tmp_path, tools):
    answer = "knowledge/demo/n0.md\ts:demo#alpha\nknowledge/demo/none.md\ts:demo#alpha\n"
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[sw.writer(answer=answer), sw.checker()],
        notes={"demo": 1},
    )
    assert table_rows(pair)[0][2] == "1"
    assert "part_of" in (pair.rs.store / "knowledge" / "demo" / "n0.md").read_text(encoding="utf-8")


def test_the_budget_used_up_by_a_topic_stops_the_next(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "one",
        "--topic",
        "two",
        "--budget",
        "0.05",
        steps=[sw.writer(), sw.checker()],
    )
    rows = table_rows(pair)
    assert [r[0] for r in rows] == ["one", "two"] and "not started: budget" in " ".join(rows[1])
    assert len(pair.rs.fake.calls) == 2 and not (pair.rs.store / "syntheses" / "two.md").exists()


def test_a_budget_the_writer_uses_up_leaves_nothing_for_the_check(tmp_path, tools):
    pair = compare(tmp_path, tools, "--topic", "demo", "--budget", "0.02", steps=[sw.writer()])
    assert pair.rs_out.code == 1 and len(pair.rs.fake.calls) == 1
    assert "budget spent" in pair.rs_out.out


FAILING = {
    "error-result": ({"error": True, "result": "boom", "cost": 0.01}, "writer session"),
    "no-result": ({"silent": True}, "without a cost report"),
    "exit": ({"exit": 3, "stderr": "died"}, "without a cost report"),
    "stop": (sw.writer(answer="STOP: no notes to use\nmore"), "STOP: no notes to use"),
    "nothing-written": (sw.writer(synthesis=False), "no synthesis written"),
    "answer-not-text": (sw.writer(answer=7), "AttributeError"),
}


@pytest.mark.parametrize("name", FAILING)
def test_a_failing_writer_fails_its_topic_and_the_run_goes_on(tmp_path, tools, name):
    step, shown = FAILING[name]
    pair = compare(tmp_path, tools, "--topic", "one", "--topic", "two", steps=[step], default=step)
    assert shown in pair.rs_out.out
    assert pair.rs_out.code == 1


@pytest.mark.parametrize("name", ["error-result", "no-result", "exit"])
def test_a_checker_that_fails_or_gives_no_result_fails_the_topic(tmp_path, tools, name):
    step = FAILING[name][0]
    pair = compare(tmp_path, tools, "--topic", "demo", steps=[sw.writer(), step], default=step)
    assert pair.rs_out.code == 1 and len(pair.rs.fake.calls) >= 2
    assert table_rows(pair)[0][-1] != "ok"


@pytest.mark.parametrize("where", ["file-absolute", "file-home", "variable"])
def test_the_global_memories_folder_is_readable_by_the_sessions(tmp_path, tools, where):
    """`MEM_MEMORIES` is taken out of the session's environment, which `session_roots` reads: only the `memories`
    config file (a path, or `~/` under `HOME`) adds a folder to the read rules."""
    named = {"file-absolute": "{root}/global", "file-home": "~/global-memories"}.get(where, "")

    def configure(each: sw.World) -> None:
        if named:
            folder = each.root / "cfg" / "agent-memory"
            folder.mkdir(parents=True, exist_ok=True)
            (folder / "memories").write_text(named.format(root=each.root) + "\n", encoding="utf-8")

    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[sw.writer(), sw.checker()],
        setup=configure,
        env=lambda each: (
            {"MEM_MEMORIES": str(each.root / "ignored")} if where == "variable" else {}
        ),
    )
    rules = [arg for arg in pair.rs.fake.argvs[0] if arg.startswith("Read(")]
    folder = pair.rs.root / ("global" if where == "file-absolute" else "home/global-memories")
    assert any(rule.endswith(f"{folder.name}/**)") for rule in rules) == bool(named), rules
    assert not any("ignored" in rule for rule in rules)


USAGE = {
    "families": {
        "claude-haiku-4-5": {"costUSD": 0.01},
        "CLAUDE-HAIKU-x": {"costUSD": "0.5"},
        "claude-opus-4": {"costUSD": None},
        "unknown-model": {},
    },
    "not-an-object": {"claude-haiku-4-5": 5},
    "bad-cost": {"claude-haiku-4-5": {"costUSD": "much"}},
}


@pytest.mark.parametrize("name", USAGE)
def test_the_cost_by_model_family_reads_the_usage_the_session_reports(tmp_path, tools, name):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "demo",
        steps=[sw.writer(usage=USAGE[name]), sw.checker()],
    )
    assert (pair.rs_out.code == 0) == (name == "families")
    assert (name == "families") == ("failed" not in table_rows(pair)[0][-1])


def test_a_session_without_a_cost_stops_every_later_topic(tmp_path, tools):
    pair = compare(tmp_path, tools, "--topic", "one", "--topic", "two", default={"silent": True})
    assert len(pair.rs.fake.calls) == 1 and "not started: budget" in pair.rs_out.out


def test_a_synthesis_that_exists_is_not_written_again(tmp_path, tools):
    def existing(each: sw.World) -> None:
        (each.store / "syntheses" / "demo.md").write_text(
            sw.SYNTHESIS.replace("TOPIC", "demo"), encoding="utf-8", newline="\n"
        )

    pair = compare(tmp_path, tools, "--topic", "demo", default={"never": True}, setup=existing)
    assert "a synthesis exists already" in pair.rs_out.out and pair.rs.fake.calls == []


def test_a_stopped_writer_leaves_its_note_in_the_closing_commit(tmp_path, tools):
    """Python's `--self-check` proves this with a fake `claude`; the binary's has no interpreter to run one."""
    note = (
        "folder = os.path.join(store, 'knowledge', 'notes')\n"
        "os.makedirs(folder, exist_ok=True)\n"
        f"open(os.path.join(folder, 'touched.md'), 'w', newline='\\n').write({cli.FAKE_NOTE!r})\n"
    )
    step = sw.writer(answer="STOP: fake", synthesis=False, extra=note)
    pair = compare(tmp_path, tools, "--topic", "one", "--topic", "two", steps=[step], default=step)
    assert pair.rs_out.code == 1 and "STOP: fake" in pair.rs_out.out
    for each in (pair.py, pair.rs):
        assert any("after one, two" in line for line in each.history())
        assert "knowledge/notes/touched.md" in each.last_commit_files()


def test_an_unknown_topic_gets_a_session_and_no_synthesis(tmp_path, tools):
    pair = compare(tmp_path, tools, "--topic", "nosuch", steps=[sw.writer(synthesis=False)])
    assert "no synthesis written" in pair.rs_out.out and len(pair.rs.fake.calls) == 1


def test_a_missing_report_ends_the_topic(tmp_path, tools):
    pair = compare(
        tmp_path, tools, "--topic", "demo", steps=[sw.writer(), {"result": "nothing written"}]
    )
    assert "arm checker report unreadable" in pair.rs_out.out


def test_several_topics_run_in_order(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "one",
        "--topic",
        "two",
        steps=[sw.writer(), sw.checker(), sw.writer(), sw.checker()],
    )
    assert [r[0] for r in table_rows(pair)] == ["one", "two"] and pair.rs_out.code == 0
    assert len(pair.rs.fake.calls) == 4


def test_a_synthesis_with_broken_frontmatter_is_checked_with_no_parts(tmp_path, tools):
    text = sw.SYNTHESIS.replace("title: TOPIC", "title: [TOPIC")
    pair = compare(tmp_path, tools, "--topic", "demo", steps=[sw.writer(text=text), sw.checker()])
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 2


def test_a_synthesis_no_one_can_judge_fails_its_topic_before_the_checker(tmp_path, tools):
    """Accepted difference: PyYAML builds a set from the tag; this build refuses before any session starts."""
    _, rs = sw.both(tmp_path, tools)
    text = sw.SYNTHESIS.replace("topics: [notes]", "topics: !!set {notes}")
    rs.fake.plan(sw.writer(text=text), sw.checker())
    out = rs.start("--topic", "demo")
    assert out.code == 1 and len(rs.fake.calls) == 1
    assert "cannot be read" in out.out and (rs.store / "syntheses" / "demo.md").is_file()


def test_a_repeated_heading_changed_by_the_fixer_stops_the_topic_and_names_the_part(
    tmp_path, tools
):
    """Accepted difference: Python puts nothing back for a repeated heading and goes on."""
    _, rs = sw.both(tmp_path, tools)
    text = sw.SYNTHESIS + "\n## Beta\n\nBeta text one. Again.\n\nSources: experience 2026-11-17\n"
    rs.fake.plan(sw.writer(text=text), sw.checker(sw.ONE_CLAIM), sw.fixer(also_beta=True))
    out = rs.start("--topic", "demo")
    assert out.code == 1 and len(rs.fake.calls) == 3
    assert "part beta" in out.out and "repeated heading" in out.out


def test_the_same_topic_twice_raises_as_python_does(tmp_path, tools):
    pair = compare(
        tmp_path,
        tools,
        "--topic",
        "one",
        "--topic",
        "one",
        steps=[sw.writer(), sw.checker()],
        same_err=False,
    )
    # the system's own words, as Python prints them: `[Errno 17] File exists` here, `[WinError 183] Cannot create a
    # file when that file already exists` on Windows (`mkdir` is a Win32 call)
    said = pair.py_out.err.strip().splitlines()[-1].split("FileExistsError: ")[1].split(": '")[0]
    assert pair.py_out.code == pair.rs_out.code == 1 and said in pair.rs_out.err


def test_the_topics_without_a_synthesis_are_the_default(tmp_path, tools):
    pair = compare(
        tmp_path, tools, steps=[sw.writer(), sw.checker()], notes={"alpha": 9, "beta": 3}
    )
    assert [r[0] for r in table_rows(pair)] == ["alpha"] and len(pair.rs.fake.calls) == 2


def test_nothing_to_do_starts_nothing(tmp_path, tools):
    pair = compare(tmp_path, tools, default={"never": True})
    assert (
        pair.rs_out.out == "mem-synthesize: no topic without a synthesis\n"
        and pair.rs.fake.calls == []
    )
    assert pair.rs_out.code == 0 and not list(pair.rs.state.glob("synthesize-*"))


@pytest.mark.parametrize("flags", [(), ("--references",)])
def test_a_dry_run_lists_the_topics_and_writes_nothing(tmp_path, tools, flags):
    pair = compare(tmp_path, tools, "--topic", "a", "--topic", "b", "--dry-run", *flags)
    assert "2 topics: a, b" in pair.rs_out.out and ("reference step" in pair.rs_out.out)
    assert pair.rs.fake.calls == [] and not list(pair.rs.state.glob("synthesize-*"))


def test_a_dry_run_of_named_topics_needs_no_mem_beside_the_binary(tmp_path, tools):
    """Python asks `mem` only for the topics nobody named; a real run still needs it."""
    rs = sw.make(tmp_path / "rs", "rs", tools)
    alone = tmp_path / "alone"
    alone.mkdir()
    binary = shutil.copy2(rs.command[0], alone)
    given = [str(binary), "--topic", "a", "--store", str(rs.store), "--claude", "x"]
    done = [
        subprocess.run(
            [*given, *more],
            env=rs.env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        for more in (["--dry-run"], [])
    ]
    assert done[0].returncode == 0 and "1 topics: a" in done[0].stdout
    assert done[1].returncode == 2 and "cannot find the mem binary" in done[1].stderr
    assert not list(rs.state.glob("synthesize-*"))


def test_a_codex_runner_is_refused_before_anything_is_written(tmp_path, tools):
    pair = compare(tmp_path, tools, "--topic", "demo", "--runner", "codex", default={"never": True})
    assert pair.rs_out.code == 2 and "runs on Claude only" in pair.rs_out.err
    assert not list(pair.rs.state.glob("synthesize-*"))


def test_a_store_that_is_no_store_is_refused(tmp_path, tools):
    compare_run(
        tmp_path,
        tools,
        lambda each: ("--topic", "a", "--store", str(each.root / "nowhere")),
        ("no writable store at",),
    )


def test_a_run_needs_a_claude_binary(tmp_path, tools):
    compare_run(
        tmp_path,
        tools,
        lambda each: (
            "--topic",
            "a",
            "--no-references",
            "--store",
            str(each.store),
            "--claude",
            "",
        ),
        ("no claude binary",),
        same_err=False,  # the binary names every place it looked, Python two of them
    )


def temp_env(folder: Path) -> dict[str, str]:
    folder.mkdir()
    return {name: str(folder) for name in ("TMPDIR", "TMP", "TEMP")}


def test_self_check_passes_as_python_does_and_leaves_nothing_behind(tmp_path, tools):
    """No model, no network: the last line and the exit code are Python's, the temporary folder is empty again, and
    neither the store nor the state folder of the caller is touched."""
    py, rs = sw.both(tmp_path, tools)
    rs.fake.plan(default={"never": True})
    before = sw.snapshot(rs)
    outs = [
        each.run("--self-check", env=temp_env(each.root / "tmp"))
        for each in (py, rs)  # no store: the check makes its own
    ]
    assert [(o.code, o.out.splitlines()[-1], o.err) for o in outs] == [
        (0, "self-check passed", "")
    ] * 2
    assert not list((rs.root / "tmp").iterdir()) and rs.fake.calls == []
    assert sw.snapshot(rs) == before
    assert_answered_by_rust(py, rs)


def test_self_check_names_the_check_that_failed(tmp_path, tools):
    """Without the `mem` binary beside it the check cannot run: exit 1, the failed check named, nothing left."""
    alone = tmp_path / "alone"
    alone.mkdir()
    binary = tools.binary(sw.ENTRY)
    shutil.copy2(binary, alone / binary.name)
    _, rs = sw.both(tmp_path, tools)
    done = subprocess.run(
        [str(alone / binary.name), "--self-check"],
        env={**rs.env, **temp_env(tmp_path / "tmp")},
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
        timeout=dw.TIMEOUT,
    )
    assert done.returncode == 1
    assert done.stdout.splitlines()[-1].startswith(
        "self-check failed: no `mem` beside this program"
    )
    assert not list((tmp_path / "tmp").iterdir())


def test_a_conflicting_form_is_a_usage_error(tmp_path, tools):
    compare_run(
        tmp_path,
        tools,
        lambda _: ("--backfill", "--topic", "a"),
        ("--backfill takes synthesis handles",),
        same_err=False,
    )


def test_a_budget_that_is_no_number_is_a_usage_error(tmp_path, tools):
    compare_run(
        tmp_path,
        tools,
        lambda each: ("--topic", "a", "--budget", "x", "--store", str(each.store)),
        ("--budget", "'x'"),
        same_err=False,
    )


def refs(*steps: dict, **given: object) -> Pair:
    """A topic written with a synthesis whose sources are notes, then the reference step."""
    return compare(
        given.pop("tmp_path"),  # pyright: ignore[reportArgumentType]
        given.pop("tools"),  # pyright: ignore[reportArgumentType]
        "--topic",
        "demo",
        "--references",
        *given.pop("args", ()),  # pyright: ignore[reportGeneralTypeIssues]
        steps=[sw.writer(text=sw.SOURCED, extra=sw.NOTE_FOR_WRITER), sw.checker(), *steps],
        **given,  # pyright: ignore[reportArgumentType]
    )


def test_the_reference_step_adds_references_and_marks_the_parts_done(tmp_path, tools):
    pair = refs(sw.references(), tmp_path=tmp_path, tools=tools)
    row = table_rows(pair)[0]
    assert pair.rs_out.code == 0 and len(pair.rs.fake.calls) == 3
    assert row[:2] == ["demo", "2"] and row[-1] == "ok"
    assert (pair.rs.state / sw.DONE_LIST).is_file()
    assert "[n0]" in (pair.rs.store / "syntheses" / "demo.md").read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("name", "step"),
    [
        ("nothing", sw.references("nothing")),
        ("none", sw.references(f"alpha | 1 | none\nbeta | 1 | {sw.TARGET}")),
        ("unreadable", sw.references(f"alpha | 1 | {sw.TARGET}\nwhat is this")),
        ("repeated", sw.references(f"alpha | 1 | {sw.TARGET}\nalpha | 1 | {sw.TARGET}")),
        ("refused", sw.references("alpha | 1 | ../knowledge/notes/zzz.md")),
        ("wrong-part", sw.references(f"zeta | 1 | {sw.TARGET}")),
        ("no-line", sw.references("I could not tell.")),
        ("error", sw.references(error=True)),
        ("no-result", {"silent": True}),
        ("not-text", sw.references(["alpha"])),
    ],
)
def test_the_reference_session_answers_are_read_as_python_reads_them(tmp_path, tools, name, step):
    pair = refs(step, tmp_path=tmp_path, tools=tools)
    assert len(pair.rs.fake.calls) == 3, name


def test_a_budget_the_loop_leaves_short_adds_no_references(tmp_path, tools):
    pair = refs(sw.references(), tmp_path=tmp_path, tools=tools, args=("--budget", "0.1"))
    assert "references not added: budget spent" in table_rows(pair)[0][-1]
    assert len(pair.rs.fake.calls) == 2


def test_a_done_list_that_cannot_be_saved_is_logged_and_the_topic_passes(tmp_path, tools):
    def block(each: sw.World) -> None:
        each.state.mkdir(parents=True, exist_ok=True)
        (each.state / sw.DONE_LIST).write_text("not json", encoding="utf-8", newline="\n")

    pair = refs(sw.references(), tmp_path=tmp_path, tools=tools, setup=block)
    assert "done list not saved" in (
        next(pair.rs.state.glob("synthesize-*")) / "log.txt"
    ).read_text(encoding="utf-8")


SESSION_PID = "session.pid"
# The fake session records its own pid in its folder, then sleeps: only a kill from the driver ends it early.
SLEEPING = {
    "py": f"import time\nopen({SESSION_PID!r}, 'w').write(str(os.getpid()))\ntime.sleep(120)",
}


def session_pid(each: sw.World) -> int:
    for found in each.state.glob(f"synthesize-*/*/work/{SESSION_PID}"):
        if text := found.read_text(encoding="utf-8"):
            return int(text)
    return 0


def interrupted(each: sw.World, sig: int, *steps: dict) -> tuple[dw.Signalled, dict]:
    """A run signalled once its sleeping session is up, and what it left: the run folder (no session pid file), the
    store and its history (the closing commit never happens)."""
    each.fake.plan(*steps, default=SLEEPING)
    args = ("--topic", "demo", "--no-references", "--store", str(each.store))
    ended, cleanup = dw.signal_run(
        each, (*args, "--claude", str(each.fake.binary)), sig, lambda: session_pid(each)
    )
    try:
        left = sw.snapshot(each)
        for name in [n for n in left["state"] if n.endswith(SESSION_PID)]:
            del left["state"][name]
        left.pop("calls")
    finally:
        cleanup()
    return ended, left


@pytest.mark.skipif(
    WINDOWS, reason="a POSIX signal; the console events are covered by the unit tests"
)
@pytest.mark.parametrize(
    "steps",
    [(), (sw.writer(), sw.checker(sw.ONE_CLAIM), sw.fixer(also_beta=True))],
    ids=["writer", "fixer"],
)
def test_an_interrupted_run_leaves_what_python_leaves(tmp_path, tools, steps):
    """SIGINT in the writer's session, and in the fixer's (with the checker's report naming one part): the session is
    gone, the next topic never starts, no closing commit and no table; Python dies by the signal, Rust exits 130."""
    py, rs = sw.both(tmp_path, tools)
    ended_py, left_py = interrupted(py, signal.SIGINT, *steps)
    ended_rs, left_rs = interrupted(rs, signal.SIGINT, *steps)
    assert not rs.deferred_to_python
    assert ended_py.session_gone and ended_rs.session_gone
    assert ended_py.code in {130, -signal.SIGINT} and ended_rs.code == 130
    assert left_rs == left_py
    assert "after" not in " ".join(rs.history()) and "table" not in left_rs


@pytest.mark.skipif(WINDOWS, reason="a POSIX signal")
@pytest.mark.parametrize(("name", "code"), [("SIGINT", 130), ("SIGTERM", 143), ("SIGHUP", 129)])
def test_the_rust_driver_ends_its_session_on_each_signal(tmp_path, tools, name, code):
    """Python dies at once on SIGTERM and SIGHUP and leaves the session running; the Rust driver ends it, and the
    topic after the interrupted one is not started."""
    _, rs = sw.both(tmp_path, tools)
    rs.fake.plan(default=SLEEPING)
    args = ("--topic", "a", "--topic", "b", "--no-references", "--store", str(rs.store))
    ended, cleanup = dw.signal_run(
        rs, (*args, "--claude", str(rs.fake.binary)), getattr(signal, name), lambda: session_pid(rs)
    )
    try:
        assert (ended.code, ended.session_gone) == (code, True)
        assert len(rs.fake.calls) == 1 and not (rs.store / "syntheses" / "b.md").exists()
        assert not any("after" in line for line in rs.history())
    finally:
        cleanup()


def killed_midway(each: sw.World) -> tuple[Path, int]:
    """A run of `each`'s version killed with its whole tree (what a hook's cleanup does, `taskkill /T /F` on Windows)
    while its session sleeps: the run folder it left and the session's pid."""
    each.fake.plan(default=SLEEPING)
    driver = subprocess.Popen(
        [
            *each.command,
            *("--topic", "demo", "--no-references", "--store", str(each.store)),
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
    (folder,) = each.state.glob("synthesize-*")
    return folder, session


@pytest.mark.parametrize(
    ("first", "second"), [("py", "rs"), ("rs", "py")], ids=["py-then-rs", "rs-then-py"]
)
def test_a_run_killed_with_its_tree_by_one_version_is_finished_by_the_other(
    tmp_path, tools, first, second
):
    """The state the two versions share: the run folder (one per run, named by its pid: the killed one is left as it
    was and nothing collides), the done list (this run touches none) and the locks. The driver holds no run lock
    (no `run.lock` is ever made) and no hook starts it; the only lock in play is the store's write lock, taken by the
    `mem` children, which the killed tree must have freed, or the second run's writes would wait."""
    world = sw.make(tmp_path / "cross", "py", tools)
    old, _ = killed_midway(replace(world, impl=first))
    left = {path.name: path.read_bytes() for path in old.rglob("*") if path.is_file()}
    world.fake.count_file.unlink(missing_ok=True)
    world.fake.plan(sw.writer(), sw.checker())
    out = replace(world, impl=second).start("--topic", "demo")
    assert out.code == 0 and (world.store / "syntheses" / "demo.md").is_file()
    assert len(list(world.state.glob("synthesize-*"))) == 2
    now = {path.name: path.read_bytes() for path in old.rglob("*") if path.is_file()}
    # `taskkill /T` ends the session before its driver, which may still write the session's empty log as it dies
    late = {"01-writer.jsonl": b""} if WINDOWS else {}
    assert now in (left, left | late)
    assert not list(world.state.rglob("run.lock")) and not (world.state / sw.DONE_LIST).exists()
    assert "mem-synthesize: after demo" in " ".join(world.history())
