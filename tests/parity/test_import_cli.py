"""Differential test of the native `mem import` and `mem import-recover` against the Python launcher (Rust port).

Same method as `test_unify_cli.py`: one machine (a project, a store with two topics, a source folder of notes) is
built once; each case resets a copy, runs the command through `mem-py`, resets again and runs the Rust binary; exit
code, stdout, stderr and every file and folder under the machine (the curation log with its time and group id
masked, the usage log) are compared. The native cases run a binary with no `mem-py` beside it, so a deferral fails;
the deferral cases show that the binary writes nothing (files and folders) and hands the call over. The text of an
argparse usage error is Python's on every system (3.12 and 3.15 word it differently).
"""

from __future__ import annotations

import datetime
import os
import re
import shutil
import sys
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
from memory_cli.commands import import_recovery
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    Call,
    Machine,
    compare,
    execute,
    init_project,
    pinned_env,
    reset,
    snapshot,
)
from support.paths import FIXTURE

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')
OLD_STAMP = "2026-01-01T00:00:00Z"  # the line a case stores before the call
STORE_TOPICS = "notes: {description: General notes}\nml: {description: Mine}\n"
NOTE = "knowledge/computing/attention-replaces-recurrence.md"
SOURCE = "../old-notes"
IMPORT = ["import", SOURCE]
NEEDS_LINKS = pytest.mark.skipif(
    sys.platform == "win32", reason="symlinks need a privilege on Windows"
)


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(STORE_TOPICS, encoding="utf-8", newline="\n")
    source = root / "home" / "old-notes"
    shutil.copytree(FIXTURE, source)
    (source / ".hidden").mkdir()
    (source / ".hidden" / "x.md").write_text("hidden\n", encoding="utf-8", newline="\n")
    study = source / "research" / "2026-11-llm-eval-methods"
    (study / "data.csv").write_text("a,b\n1,2\n", encoding="utf-8", newline="\n")
    (study / "__pycache__").mkdir()
    (study / "__pycache__" / "m.pyc").write_bytes(b"\x00")
    (source / ".sources" / "2017-vaswani-attention").mkdir(parents=True)
    (source / ".sources" / "2017-vaswani-attention" / "paper.txt").write_text(
        "text\n", encoding="utf-8", newline="\n"
    )
    return machine


@pytest.fixture(autouse=True)
def real_log_stamps(monkeypatch):
    """Python stamps the log with the real clock and a random group: the format and the window are checked, the
    values masked, and every line of a call shares its group."""
    content = world._content
    opened = datetime.datetime.now(datetime.UTC).replace(microsecond=0)

    def masked(path, relative):
        data = content(path, relative)
        if path.name != ".curation-log" or not isinstance(data, bytes):
            return data
        closed = datetime.datetime.now(datetime.UTC)
        for stamp in LOG_STAMP.findall(data):
            at = datetime.datetime.strptime(stamp.decode(), "%Y-%m-%dT%H:%M:%SZ").replace(
                tzinfo=datetime.UTC
            )
            if stamp != OLD_STAMP.encode():
                assert opened <= at <= closed, (stamp, opened, closed)
        groups = list(dict.fromkeys(LOG_GROUP.findall(data)))
        data = LOG_STAMP.sub(b'"t": "MASKED"', data)
        for number, group in enumerate(groups):
            data = data.replace(group, b"GROUP%030d" % number)
        return data

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("import-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def source_of(work: Path) -> Path:
    return work / "home" / "old-notes"


def ran(rig, calls: list[Call], setup: Callable[[Path], None] | None = None):
    lone, machine, tmp_path = rig
    return compare(lone, machine, tmp_path, calls, setup)


def importing(*flags: str) -> Call:
    return Call([*IMPORT, *flags])


# --- what `import` copies ------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "flags",
    [
        (),
        ("--dry-run",),
        ("--with-sources",),
        ("--research-data",),
        ("--dry-run", "--with-sources"),
    ],
    ids=" ".join,
)
def test_a_first_import_and_its_dry_run_report_what_python_reports(flags, lone, machine, tmp_path):
    [(code, out, err)] = ran((lone, machine, tmp_path), [importing(*flags)])
    assert (code, err) == (0, "")
    assert "files: " in out and "topics: " in out


def test_the_source_may_be_spelled_in_any_way_python_resolves(lone, machine, tmp_path):
    calls = [Call(["import", "./../old-notes/./", "--dry-run"]), Call(["import", "../old-notes//"])]
    results = ran((lone, machine, tmp_path), calls)
    assert [code for code, _, _ in results] == [0, 0]


def test_a_second_import_finds_everything_identical(lone, machine, tmp_path):
    results = ran((lone, machine, tmp_path), [importing(), importing()])
    assert "0 copied" in results[1][1] and results[1][0] == 0


def changed_in_store(work: Path) -> None:
    path = store_of(work) / NOTE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes((source_of(work) / NOTE).read_bytes() + b"\nMine.\n")


def log_without_final_newline(work: Path) -> None:
    (store_of(work) / ".curation-log").write_bytes(
        b'{"t": "2026-01-01T00:00:00Z", "action": "x", "handle": "h", "before": "b"}'
    )


@pytest.mark.parametrize(
    "flags", [(), ("--overwrite",), ("--overwrite", "--dry-run")], ids=" ".join
)
def test_a_changed_file_is_a_conflict_until_overwrite_and_its_text_goes_to_the_log(
    flags, lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        changed_in_store(work)
        log_without_final_newline(work)

    [(code, out, err)] = ran((lone, machine, tmp_path), [importing(*flags)], setup)
    assert (code, err) == (0, "")
    assert ("1 conflicts" in out) == (not flags or flags == ("--dry-run",))


def test_the_topics_are_united_and_a_differing_id_is_kept(lone, machine, tmp_path):
    [(code, out, _)] = ran((lone, machine, tmp_path), [importing()])
    assert code == 0 and "topics kept:\n  ml\n" in out
    text = (store_of(tmp_path / "m") / "topics.yaml").read_text("utf-8")
    assert text.startswith(STORE_TOPICS) and "llm: {description: Large language models" in text


def test_a_store_topics_file_without_a_final_newline_gets_one_before_the_new_topics(
    lone, machine, tmp_path
):
    def setup(work: Path) -> None:
        (store_of(work) / "topics.yaml").write_text(
            STORE_TOPICS.rstrip("\n"), encoding="utf-8", newline="\n"
        )

    [(code, _, err)] = ran((lone, machine, tmp_path), [importing()], setup)
    assert (code, err) == (0, "")


# --- what it skips and flags ---------------------------------------------------------------------------------------


@NEEDS_LINKS
def test_a_link_in_the_source_is_skipped_at_any_depth(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        source = source_of(work)
        outside = work / "home" / "outside"
        outside.mkdir()
        (outside / "b.md").write_text("TOPSECRET\n", encoding="utf-8", newline="\n")
        (source / "literature" / "x").mkdir(parents=True, exist_ok=True)
        (source / "literature" / "x" / "a.md").symlink_to(outside / "b.md")
        (source / "literature" / "y").symlink_to(outside, target_is_directory=True)
        (source / "topics.yaml").rename(source / "topics.real")
        (source / "topics.yaml").symlink_to(source / "topics.real")
        (source / "research").rename(source / "research.real")
        (source / "research").symlink_to(source / "research.real", target_is_directory=True)

    [(code, out, err)] = ran((lone, machine, tmp_path), [importing()], setup)
    assert (code, err) == (0, "")
    assert "skipped symlinks:" in out and "literature/y" in out and "topics.yaml" in out


@NEEDS_LINKS
def test_a_link_in_the_store_makes_the_file_skipped(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        elsewhere = work / "home" / "elsewhere"
        (store_of(work) / "knowledge").symlink_to(elsewhere, target_is_directory=True)

    [(code, out, err)] = ran((lone, machine, tmp_path), [importing()], setup)
    assert (code, err) == (0, "") and "knowledge/computing" in out


def flagged_files(work: Path) -> None:
    source = source_of(work)
    (source / "literature" / "secret.md").write_text(
        "password: hunter2hunter2\n", encoding="utf-8", newline="\n"
    )
    (source / "research" / "2026-11-llm-eval-methods" / "notes.md").write_bytes(
        "password: hunter2hunter2\n".encode("utf-16")
    )
    (source / "knowledge" / "binary.md").write_bytes(b"password: hunter2hunter2\x00\xff")
    (source / "knowledge" / "bad-utf8.md").write_bytes(b"caf\xc3 password: hunter2hunter2\xff\n")
    (source / "knowledge" / "zebra.md").write_text("A zebra.\n", encoding="utf-8", newline="\n")
    terms = work / "home" / "config" / "mem" / "forbidden-terms"
    terms.parent.mkdir(parents=True, exist_ok=True)
    terms.write_text("zebra\nsoft:giraffe\n", encoding="utf-8", newline="\n")


def test_a_file_with_a_secret_or_a_forbidden_term_is_flagged_and_still_copied(
    lone, machine, tmp_path
):
    [(code, out, err)] = ran((lone, machine, tmp_path), [importing()], flagged_files)
    assert (code, err) == (0, "")
    assert "flagged:\n  knowledge/bad-utf8.md" in out and "knowledge/zebra.md" in out


# --- what it refuses -----------------------------------------------------------------------------------------------


@pytest.mark.parametrize(
    "args",
    [
        ["import", os.path.join("..", "missing")],
        [
            "import",
            os.path.join(
                "..", "old-notes", "knowledge", "computing", "attention-replaces-recurrence.md"
            ),
        ],
        ["import", "../store"],
        ["import", os.path.join("..", "store", "knowledge")],
        ["import", "../.."],
    ],
    ids=" ".join,
)
def test_a_source_that_is_no_folder_or_overlaps_the_store_is_refused(args, lone, machine, tmp_path):
    [(code, _, err)] = ran((lone, machine, tmp_path), [Call(args)])
    assert code == 2 and err.startswith("mem: ")


def test_a_store_without_the_marker_is_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    [(code, _, err)] = ran((lone, machine, tmp_path), [importing()], setup)
    assert code == 2 and "read-only" in err


def test_a_sandboxed_import_is_refused(lone, machine, tmp_path):
    [(code, _, err)] = ran((lone, machine, tmp_path), [Call(IMPORT, env={"MEM_SANDBOX": "1"})])
    assert code == 2 and "import is off" in err


def test_the_root_option_names_the_store_and_the_source_is_read_from_there(lone, machine, tmp_path):
    call = Call(["--root", "../store", "import", "../old-notes"], where="elsewhere")
    [(code, _, err)] = ran((lone, machine, tmp_path), [call])
    assert (code, err) == (0, "")


# --- recovery ------------------------------------------------------------------------------------------------------


def interrupted(work: Path) -> None:
    """An import that stopped after its first file: the journal, the new file and the old one half done."""
    store = store_of(work)
    after = (STORE_TOPICS + "extra: {}\n").encode()
    first = store / "knowledge" / "a.md"
    first.parent.mkdir(parents=True)
    first.write_bytes(b"old\n")
    (store / ".import-recovery").mkdir()
    import_recovery.publish(store, {first: b"new\n", store / "topics.yaml": after})
    first.write_bytes(b"new\n")
    (store / "topics.yaml").write_bytes(after)


def diverged(work: Path) -> None:
    interrupted(work)
    (store_of(work) / "knowledge" / "a.md").write_bytes(b"someone else\n")


@pytest.mark.parametrize(
    ("setup", "answer"),
    [
        (None, "No interrupted import."),
        (interrupted, "Interrupted import rolled back."),
        (diverged, ""),
    ],
    ids=["none", "interrupted", "diverged"],
)
def test_import_recover_rolls_the_journal_back_as_python_does(
    setup, answer, lone, machine, tmp_path
):
    [(code, out, err)] = ran((lone, machine, tmp_path), [Call(["import-recover"])], setup)
    assert (code, out.strip()) == ((0, answer) if answer else (2, ""))
    assert bool(err) == (not answer)


def test_an_import_waits_for_the_recovery_of_an_interrupted_one(lone, machine, tmp_path):
    results = ran(
        (lone, machine, tmp_path), [importing(), Call(["import-recover"]), importing()], interrupted
    )
    assert [code for code, _, _ in results] == [2, 0, 0]
    assert "mem import-recover" in results[0][2]


def test_a_dry_run_also_stops_at_an_interrupted_import(lone, machine, tmp_path):
    [(code, _, err)] = ran((lone, machine, tmp_path), [importing("--dry-run")], interrupted)
    assert code == 2 and "interrupted" in err


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, setup=None, **options):
    """Python answers: the binary leaves the machine as it was (files and folders) and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    calls = [Call(args, **options)]
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def odd_topics(work: Path) -> None:
    (source_of(work) / "topics.yaml").write_text(
        "cs: {description: 'Machine learning, basics'}\n", encoding="utf-8", newline="\n"
    )


def not_json(work: Path) -> None:
    folder = store_of(work) / ".import-recovery"
    folder.mkdir()
    (folder / "journal.json").write_text("not json", encoding="utf-8", newline="\n")


DEFERRED = {
    "help": (["import", "--help"], None),
    "short-help": (["import", "-h"], None),
    "no-source": (["import"], None),
    "two-sources": (["import", SOURCE, SOURCE], None),
    "an-equals-form": (["import", SOURCE, "--overwrite=1"], None),
    "a-home-folder": (["import", "~/notes"], None),
    "topics-in-another-style": (IMPORT, odd_topics),
    "recover-with-a-word": (["import-recover", "x"], None),
    "recover-help": (["import-recover", "--help"], None),
    "a-journal-python-alone-words": (["import-recover"], not_json),
}


ANSWERED = {
    "a-home-folder": (2, "the source is not a folder: "),
    "a-journal-python-alone-words": (2, "is not a readable recovery journal"),
    "topics-in-another-style": (
        0,
        "topics",
        {"home/store/topics.yaml": "cs:", f"home/store/{NOTE}": "claim:"},
    ),
}


@pytest.mark.parametrize("name", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_untouched(name, lone, beside, machine, tmp_path):
    args, setup = DEFERRED[name]
    if name in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[name])
        return
    defers((lone, beside, machine, tmp_path), args, setup)
