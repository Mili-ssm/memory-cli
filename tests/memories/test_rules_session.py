import datetime
import io
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
from memory_cli import mem
from memory_cli.commands import hooks
from memory_cli.memories import records, rules
from support.lessons import FIT, pad, write
from support.markers import posix_permissions
from support.store import gfolder

__all__ = ["gfolder"]  # re-exported: pytest finds the fixture in this module by its name

pytestmark = pytest.mark.slow

LINE1 = "memory: the mem command searches notes and memories (skill: memory)."


@pytest.fixture
def project(tmp_path, monkeypatch):
    root = tmp_path / "proj"
    root.mkdir()
    subprocess.run(["git", "-C", str(root), "init", "-q"], check=True)
    monkeypatch.setenv("MEM_PROJECT", str(root))
    return root


def run(capsys, *argv):
    capsys.readouterr()
    assert mem.main(["session-index", *argv]) == 0
    return capsys.readouterr().out


def test_with_no_short_form_anywhere_the_text_is_byte_for_byte_what_it_was(
    project, gfolder, capsys
):
    write("Retries need idempotency keys on payment calls.")
    write("Pottery glaze firing needs a slow cooling ramp.")
    out = run(capsys)
    expected = [LINE1 + " Global memories: 2.", *hooks._INDEX_RULES.split("\n")[1:]]
    assert out == "\n".join(expected) + "\n"


def _plain_setup(setup, tmp_path):
    store = None
    if setup == "store":
        store = tmp_path / "store"
        (store / "knowledge" / "d").mkdir(parents=True)
        (store / "knowledge" / "d" / "n.md").write_text("x", encoding="utf-8")
    if setup == "list":
        for i in range(4):
            assert (
                mem.main(["remember", "--kind", "lesson", "--claim", f"Plain project memory {i}."])
                == 0
            )
    options: dict[str, Any] = {"limit": 5} if setup == "list" else {}
    if setup == "notice":
        options["notice"] = "memory: the last curation run failed (test notice)."
    return store, options


@pytest.mark.parametrize("setup", ["store", "list", "notice"])
def test_without_short_forms_the_text_is_unchanged_in_other_setups(
    project, gfolder, tmp_path, setup
):
    store, options = _plain_setup(setup, tmp_path)
    today, folder = datetime.date.today(), records.project_dir(project)
    plain = hooks.session_index(store, folder, gfolder, today, **options)
    write("First lesson without a short form.")
    write("Second lesson without a short form.")
    with_lessons = hooks.session_index(store, folder, gfolder, today, **options)
    # the head line holds the counts that the two records change ("Global memories: N"); everything after it must match
    assert with_lessons.split("\n")[0] != plain.split("\n")[0]
    assert with_lessons.split("\n")[1:] == plain.split("\n")[1:]
    assert rules.HEADER not in with_lessons and "more lesson" not in with_lessons
    if setup == "list":
        assert "Plain project memory" in with_lessons
    if setup == "notice":
        assert options["notice"] in with_lessons


def test_rules_block_and_more_line_are_in_the_text_in_order(project, gfolder, capsys):
    write(
        "Run the checks lesson.",
        short=pad("Run the checks before you report a change."),
        weight="strong",
    )
    for i in range(FIT):
        write(f"Other lesson {i}.", short=pad(f"Other rule {i}."))
    out = run(capsys, "--list", "5")
    assert (
        out.index("To remember:")
        < out.index(rules.HEADER)
        < out.index("- Run the checks")
        < out.index("More lessons (mem rules")
    )
    assert out.count("\n- Other rule") == FIT - 1 and "(the user vouched for it)" not in out


def test_project_rows_keep_their_own_limit(project, gfolder, capsys):
    write("Project one.", short="Project rule one.", scope="project")
    for i in range(40):
        assert (
            mem.main([
                "remember",
                "--kind",
                "lesson",
                "--claim",
                f"Project memory {i} " + "word " * 25,
            ])
            == 0
        )
    stats = {}
    folder = records.project_dir(project)
    text = hooks.session_index(None, folder, gfolder, datetime.date.today(), limit=50, stats=stats)
    assert stats["rules"] == 1
    block = "\n".join([
        *rules.block(
            rules.choose(records.load_memories(folder, "project"), [], datetime.date.today())
        )
    ])
    assert block in text and "  m:" in text
    assert len(text.replace(block + "\n", "")) <= hooks._INDEX_LIMIT


@pytest.mark.inprocess_only
def test_a_failure_while_choosing_changes_nothing_else(project, gfolder, capsys, monkeypatch):
    write("A lesson.", short="A rule that loads.")
    with_rules = run(capsys)
    assert rules.HEADER in with_rules

    def boom(*a, **k):
        raise RuntimeError("no")

    monkeypatch.setattr(rules, "choose", boom)
    out = run(capsys)
    assert rules.HEADER not in out
    assert out.split("\n") == [
        line
        for line in with_rules.split("\n")
        if line not in {"- A rule that loads.", rules.HEADER}
    ]


@posix_permissions
def test_an_unreadable_global_folder_keeps_the_text(project, gfolder, capsys):
    write("A lesson.", short="A rule that loads.")
    assert mem.main(["remember", "--kind", "lesson", "--claim", "A project memory."]) == 0
    gfolder.chmod(0)
    try:
        out = run(capsys)
    finally:
        gfolder.chmod(0o755)
    assert out.startswith(LINE1) and "To remember:" in out and rules.HEADER not in out
    assert "This project: 1 memory." in out  # a line only the full text has


def test_the_hook_log_counts_rules(project, gfolder, capsys, monkeypatch):
    for i in range(FIT + 1):
        write(f"Lesson {i}.", short=pad(f"Rule {i}."))
    monkeypatch.setattr(
        sys, "stdin", io.StringIO(json.dumps({"cwd": str(project), "source": "startup"}))
    )
    out = run(capsys, "--hook")
    line = json.loads(
        (Path(os.environ["MEM_DATA"]) / "hooks" / "log.jsonl").read_text().splitlines()[-1]
    )
    assert line["rules"] == FIT and line["rules_left"] == 1
    assert line["rules_chars"] == len(
        "\n".join([*out.split("\n")[out.split("\n").index(rules.HEADER) :]]).rstrip("\n")
    )
    assert all(isinstance(v, (int, str, type(None))) for v in line.values())
    assert "Rule" not in json.dumps(line)


def test_a_lesson_awaiting_triage_is_not_counted_in_the_line_or_the_log(project, gfolder, capsys):
    write("Ready lesson.", short="Ready rule.")
    write(
        "Waiting lesson.", short="Waiting rule.", weight="strong", confirm=False
    )  # last: no triage accept follows
    folder = records.project_dir(project)
    stats = {}
    text = hooks.session_index(None, folder, gfolder, datetime.date.today(), stats=stats)
    waiting = [m for m in records.load_memories(gfolder, "global") if m.triage == "pending"]
    assert waiting, "the setup must leave one lesson awaiting triage"
    assert "Triage: 1 general lesson awaits" in text and "more lesson" not in text
    assert stats["rules"] == 1 and stats["rules_left"] == 0


@pytest.mark.inprocess_only
def test_the_folders_are_read_once(project, gfolder, capsys, monkeypatch):
    write("A lesson.", short="A rule that loads.")
    write("Project lesson.", short="A project rule.", scope="project")
    calls = []
    real = records.load_memories

    def counting(folder, scope, *a, **k):
        calls.append(scope)
        return real(folder, scope, *a, **k)

    monkeypatch.setattr(records, "load_memories", counting)
    out = run(capsys)
    assert rules.HEADER in out and "A project rule." in out
    assert calls.count("global") == 1 and calls.count("project") == 1


def test_the_option_off_removes_the_block_and_nothing_else(project, gfolder, capsys, monkeypatch):
    write("A lesson.", short=pad("A rule that loads."))
    for i in range(FIT):
        write(f"Other lesson {i}.", short=pad(f"Other rule {i}."))
    on = run(capsys)
    assert rules.HEADER in on and "More lessons (mem rules" in on
    monkeypatch.setenv("MEM_LOADED_RULES", "off")
    off = run(capsys)
    assert off.split("\n") == [
        x
        for x in on.split("\n")
        if x != rules.HEADER
        and not x.startswith(("- A rule", "- Other rule", "More lessons (mem rules"))
    ]
    stats = {}
    hooks.session_index(
        None, records.project_dir(project), gfolder, datetime.date.today(), stats=stats
    )
    assert stats == {"rules": 0, "rules_left": 0, "rules_chars": 0}


def _lessons():
    for i in range(3):
        write(f"Lesson {i}.", short=f"Rule {i}.")


def test_session_start_uses_the_layout_variable(project, gfolder, capsys, monkeypatch):
    _lessons()
    monkeypatch.delenv("MEM_RULES_LAYOUT", raising=False)
    before = run(capsys)
    assert "other:" not in before
    monkeypatch.setenv("MEM_RULES_LAYOUT", "grouped")
    grouped = run(capsys)
    assert "other:\n- Rule" in grouped
    monkeypatch.delenv("MEM_RULES_LAYOUT")
    assert run(capsys) == before
    monkeypatch.setenv("MEM_RULES_LAYOUT", "nonsense")
    assert run(capsys) == before
    stats = {}
    monkeypatch.setenv("MEM_RULES_LAYOUT", "grouped")
    hooks.session_index(
        None, records.project_dir(project), gfolder, datetime.date.today(), stats=stats
    )
    printed = rules.HEADER + grouped.split(rules.HEADER, 1)[1].rstrip("\n")
    assert stats["rules_chars"] == len(printed) and "other:" in printed


def test_rules_off_prints_no_block_in_either_layout(project, gfolder, capsys, monkeypatch):
    _lessons()
    monkeypatch.setenv("MEM_LOADED_RULES", "off")
    monkeypatch.delenv("MEM_RULES_LAYOUT", raising=False)
    flat = run(capsys)
    monkeypatch.setenv("MEM_RULES_LAYOUT", "grouped")
    assert run(capsys) == flat and rules.HEADER not in flat and "other:" not in flat
