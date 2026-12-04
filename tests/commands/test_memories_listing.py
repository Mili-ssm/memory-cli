"""`mem memories`: the handle list and the entry headings that scripts and the plugin read stay stable.

No engine pass runs `mem memories` through a subprocess (the passes in `entry/` and `synthesize/` parse
`curate --notes`, `search` and `show`); the source scan below keeps it so, because a pass that did would
parse a listing whose default form is compact.
"""

import re
import shlex
import subprocess
from pathlib import Path

import pytest
from memory_cli import mem
from support.store import days_ago, put

PACKAGE = Path(__file__).resolve().parents[2] / "memory_cli"
SPAWNED_MEMORIES = re.compile(r"\bmem(?:_text)?\([^)]*\"memories\"")


@pytest.fixture
def project(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    return root / ".memory"


def run(capsys, *argv):
    code = mem.main(list(argv))
    return code, capsys.readouterr().out


def test_no_engine_pass_spawns_mem_memories():
    spawners = [
        str(path.relative_to(PACKAGE))
        for path in PACKAGE.rglob("*.py")
        if SPAWNED_MEMORIES.search(path.read_text(encoding="utf-8"))
    ]
    assert spawners == []


def test_names_are_one_handle_per_line_before_the_footer(project, capsys):
    put(project, "old", "Older lesson here", created=days_ago(5))
    put(project, "new", "Newer lesson here", created=days_ago(1))
    code, out = run(capsys, "memories", "--names")
    assert code == 0
    assert out == "m:new\nm:old\n\n2 memories · 0 topics (2 without topic)\n"


def test_every_listing_form_ends_with_the_count_line(project, capsys):
    put(project, "only", "A single lesson here")
    for flags in ([], ["--names"], ["--pretty"]):
        out = run(capsys, "memories", *flags)[1]
        assert out.endswith("1 memory · 0 topics (1 without topic)\n")
    assert "m:only" in out


def fill(project, count=5):
    for i in range(count):
        put(project, f"m{i}", f"Claim number {i}", created=days_ago(i + 1))


def test_the_default_is_one_search_line_per_memory(project, capsys):
    put(project, "a1", "Alpha  claim\twith gaps", extra="topic: alpha\n", created=days_ago(2))
    put(project, "z1", "No topic here", kind="state", created=days_ago(1))
    out = run(capsys, "memories")[1]
    assert out == (
        f"m:z1\t[memory: state, observed 1, created {days_ago(1)}]\tNo topic here\n"
        f"m:a1\t[memory: lesson, observed 1, created {days_ago(2)}]\tAlpha claim with gaps\n\n"
        "2 memories · 1 topic (1 without topic)\n"
    )


def test_the_default_marks_stages_and_pretty_groups_the_lines(project, capsys):
    put(project, "gone", "Gone thing", status="forgotten", extra="topic: t\n")
    out = run(capsys, "memories", "--dead", "--pretty")[1]
    assert out.startswith("## t (1)\n\nm:gone\t[memory: lesson, observed 1, ")
    assert out.splitlines()[2].endswith(", forgotten]\tGone thing")


def test_full_prints_the_topic_only_when_there_is_one(project, capsys):
    put(project, "a1", "Alpha", extra="topic: alpha\n", created=days_ago(2))
    put(project, "z1", "No topic", created=days_ago(1))
    out = run(capsys, "memories", "--full")[1]
    assert f"### m:a1\nlesson · topic: alpha · observed 1 · {days_ago(2)}\n\nAlpha\n" in out
    assert f"### m:z1\nlesson · observed 1 · {days_ago(1)}\n\nNo topic\n" in out
    assert "topic: none" not in out


def test_limit_and_offset_page_the_list_and_say_how_to_continue(project, capsys):
    fill(project)
    out = run(capsys, "memories", "--limit", "2")[1]
    assert [ln.split("\t")[0] for ln in out.splitlines() if ln.startswith("m:")] == ["m:m0", "m:m1"]
    assert "-- 3 more memories; continue with: mem memories --limit 2 --offset 2\n2 memories" in out
    out = run(capsys, "memories", "--limit", "2", "--offset", "4")[1]
    assert (
        "m:m4" in out
        and "more memor" not in out
        and out.endswith("1 memory · 0 topics (1 without topic)\n")
    )
    out = run(capsys, "memories", "--offset", "4", "--names")[1]
    assert out.startswith("m:m4\n")
    out = run(capsys, "memories", "--limit", "4", "--full")[1]
    assert (
        out.count("### m:") == 4
        and "-- 1 more memory; continue with: mem memories --full --limit 4 --offset 4" in out
    )


def test_limit_and_offset_refuse_a_value_out_of_range(project, capsys):
    for flags in (["--limit", "-1"], ["--offset", "-1"], ["--limit", "x"]):
        with pytest.raises(SystemExit) as raised:
            mem.main(["memories", *flags])
        assert raised.value.code == 2
    assert "must be" in capsys.readouterr().err


def test_the_default_page_is_50_and_names_the_overview_and_the_continuation(project, capsys):
    for i in range(52):
        put(project, f"m{i:02d}", f"Claim {i}", created=days_ago(i + 1))
    out = run(capsys, "memories")[1]
    assert out.count("\nm:") + out.startswith("m:") == 50
    assert (
        "-- 2 more memories; --names lists them all by handle; continue with: mem memories --offset 50\n"
        "50 memories" in out
    )
    out = run(capsys, "memories", "--offset", "50")[1]
    assert out.count("\nm:") + out.startswith("m:") == 2 and "more memor" not in out


def test_limit_zero_and_names_print_everything(project, capsys):
    for i in range(52):
        put(project, f"m{i:02d}", f"Claim {i}", created=days_ago(i + 1))
    for flags in (["--limit", "0"], ["--names"], ["--pretty", "--names"], ["--kind", "lesson"]):
        out = run(capsys, "memories", *flags)[1]
        assert out.count("m:m") == 52 and "more memor" not in out
        assert out.endswith("52 memories · 0 topics (52 without topic)\n")


def test_filters_apply_before_the_default_page(project, capsys):
    for i in range(52):
        put(project, f"m{i:02d}", f"Claim {i}", kind="state" if i < 3 else "lesson")
    out = run(capsys, "memories", "--kind", "state")[1]
    assert out.count("m:m") == 3 and "more memor" not in out


def test_kind_prints_every_state_memory_past_the_default_page(project, capsys):
    for i in range(51):
        put(project, f"s{i:02d}", f"State {i}", kind="state", created=days_ago(i + 1))
    out = run(capsys, "memories", "--kind", "state")[1]
    assert out.count("m:s") == 51 and "more memor" not in out


def test_an_explicit_limit_pages_names(project, capsys):
    fill(project)
    out = run(capsys, "memories", "--names", "--limit", "2")[1]
    assert (
        out.startswith("m:m0\nm:m1\n")
        and "-- 3 more memories; continue with: mem memories --names --limit 2 --offset 2\n" in out
    )


def test_the_continuation_is_a_command_that_prints_the_next_page(project, capsys):
    for i in range(5):
        put(project, f"m{i}", f"Claim {i}", kind="pitfall", created=days_ago(i + 1))
    put(project, "x", "Other kind", created=days_ago(9))
    first = run(capsys, "memories", "--kind", "pitfall", "--limit", "2", "--pretty")[1]
    line = next(ln for ln in first.splitlines() if ln.startswith("-- "))
    command = line.split("continue with: ")[1]
    assert command.startswith("mem memories ") and "--kind pitfall" in command
    argv = shlex.split(command)[1:]
    second = run(capsys, *argv)[1]
    assert second.count("m:m") == 2 and "m:m2" in second and "m:m3" in second
    assert "m:m4" not in second and "m:x" not in second
