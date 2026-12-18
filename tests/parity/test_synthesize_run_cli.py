"""Differential test of the Rust `mem-synthesize` (topics, `--no-references`) against the Python entry.

The Rust binary is not registered yet (`process_mode.UNROUTED_BINARIES`): each case starts it as a process in an
install of its own and Python's entry on an equal store, with the fake `claude` answering the same plan, then compares
the exit code, both streams, the run folder (every file, byte for byte, with the clock masked), the store (the git
objects aside), its history and every call the fake recorded (arguments, environment, folder, settings). Every
native case proves with `ran_natively` that the binary answered. What this half does not serve is refused with a
message and no write.
"""

from __future__ import annotations

import os
import subprocess
from typing import TYPE_CHECKING, NamedTuple

import pytest
from parity import driver_world as dw
from parity import synthesize_run_world as sw
from support import process_mode

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence
    from pathlib import Path

pytestmark = pytest.mark.slow


class Pair(NamedTuple):
    py: sw.World
    rs: sw.World
    py_out: dw.Outcome
    rs_out: dw.Outcome
    shown: dict


@pytest.fixture(scope="module")
def tools(tmp_path_factory) -> dw.Install:
    try:
        return dw.install(tmp_path_factory.mktemp("synthesize-run-tools"), entries=(sw.ENTRY,))
    except (OSError, subprocess.CalledProcessError, RuntimeError) as exc:
        if process_mode.rust() or os.environ.get("CI"):
            raise
        pytest.skip(f"the Rust binary or the launcher is not available: {exc}")


def assert_same(py_snap: dict, rs_snap: dict, same_err: bool) -> None:
    """Every part of the two snapshots is equal; with `same_err` false (a crash: Python prints a traceback, Rust one
    line) the outcome is compared without its stderr."""
    if not same_err:
        py_snap, rs_snap = ({**each, "outcome": each["outcome"][:2]} for each in (py_snap, rs_snap))
    for part, py_part in py_snap.items():
        rs_part = rs_snap[part]
        if isinstance(py_part, dict):
            for name in sorted(py_part.keys() | rs_part.keys()):
                assert py_part.get(name) == rs_part.get(name), f"{part}: {name}"
        assert py_part == rs_part, (part, py_part, rs_part)


def assert_answered_by_rust(py: sw.World, rs: sw.World) -> None:
    """The Rust binary answered the Rust world and no Python driver ran in it, while the Python world did start its
    Python driver: the log of Python starts works, so an empty one in the Rust world means no hand-over."""
    assert py.python_drivers, "the log of Python starts shows no Python driver in the Python world"
    assert rs.native_drivers and not rs.deferred_to_python
    if rs.fake.calls:  # a session of the fake `claude` is a logged Python start: the full proof
        assert dw.ran_natively(rs)


def compare(  # ruff: ignore[too-many-arguments] - one keyword per way a case changes the run
    tmp_path: Path,
    tools: dw.Install,
    *args: str,
    steps: Sequence[dict] = (),
    default: dict | None = None,
    notes: dict[str, int] | None = None,
    setup: Callable[[sw.World], None] | None = None,
    env: dict[str, str] | Callable[[sw.World], dict[str, str]] | None = None,
    same_err: bool = True,
) -> Pair:
    """One run on two identical worlds; the whole snapshot of each must be equal, and the Rust side must have been
    answered by the binary, no Python driver."""
    py, rs = sw.both(tmp_path, tools, notes)
    outs = []
    for each in (py, rs):
        if setup is not None:
            setup(each)
        each.fake.plan(*steps, default=default)
        outs.append(each.start(*args, env=env(each) if callable(env) else env))
    py_snap, rs_snap = sw.snapshot(py, outs[0]), sw.snapshot(rs, outs[1])
    assert_same(py_snap, rs_snap, same_err)
    assert_answered_by_rust(py, rs)
    return Pair(py, rs, outs[0], outs[1], rs_snap)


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
    )


@pytest.mark.parametrize(
    "args",
    [
        ("--topic", "demo"),
        ("--backfill",),
        ("--backfill", "s:demo"),
        ("--self-check",),
    ],
    ids=["references", "backfill", "backfill-handle", "self-check"],
)
def test_what_this_half_does_not_serve_is_refused_and_writes_nothing(tmp_path, tools, args):
    _, rs = sw.both(tmp_path, tools)
    rs.fake.plan(default={"never": True})
    before = sw.snapshot(rs)
    out = rs.run(*args, "--store", str(rs.store), "--claude", str(rs.fake.binary))
    assert out.code == 2 and "not served" in out.err and not out.out
    assert sw.snapshot(rs) == before and rs.fake.calls == []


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
