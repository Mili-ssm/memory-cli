"""Differential test of the native `mem synthesis rename`, `remove` and `detach` against the Python launcher (Task
R9b2 of the Rust port plan).

Same method as `test_synthesis_attach_cli.py`: one machine (a project, a store with a topic tree, knowledge notes that
are part of sections, syntheses, a data folder) is built once; each case resets a copy, runs the command through
`mem-py`, resets again and runs the Rust binary with no `mem-py` beside it; exit code, stdout, stderr and every file
under the machine (the curation log with its stamps and group ids masked) are compared, so a deferral fails.
Every refusal of Python's is the binary's own. What stays Python's, before any write: a note that is part of the
section and has a carriage return or a byte order mark, a synthesis Python loads with an error the binary cannot tell,
a heading with an accent, a log Python cannot append to, `synthesis edit` (the unit and reference engine is not ported)
and what argparse answers. The rollback after a file that cannot be written is the unit test of
`logged::write_logged`: no state of a store makes a swap fail after the writable check, and the in-process test of
`tests/commands/test_synthesis_structure.py` that makes Python fail it patches Python's own internals.
"""

from __future__ import annotations

import datetime
import os
import re
import stat
import sys
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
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

if TYPE_CHECKING:
    from collections.abc import Callable
    from pathlib import Path

pytestmark = pytest.mark.slow

TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\nloose: null\n"


def note(part_of: str | None, claim: str = "LRU evicts the oldest.", *, extra: str = "") -> str:
    link = "" if part_of is None else f'part_of: "{part_of}"\npart_of_hash: "u:0123456789"\n'
    return (
        f"---\nclaim: {claim}\ntopics: [cache]\nconfidence: high\nlevel: basic\norigin: research\n"
        f"updated: '2026-12-01'\n{link}{extra}---\n\n## Claim\n\nBody.\n"
    )


QUEUES = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n\n"
    "## Cited\n\nCaches evict.\n\n"
    "## Last\n\nFinal words.\n\nSources: https://example.org/queues\n"
)
SHARDS = (
    "---\ntitle: Shards\ntopics: [shard]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nOnly the summary.\n\n## Basics\n\nShards split.\n"
)
STORE_FILES = {
    # folders that differ where a string order and a path order differ: `cache/` before `cache-a/`
    "knowledge/cache/lru.md": note("queues#basics"),
    "knowledge/cache/mru.md": note("queues#basics", "MRU evicts the newest."),
    "knowledge/cache-a/arc.md": note("queues#basics", "ARC adapts."),
    "knowledge/cache/fifo.md": note("queues#cited", "FIFO evicts first in."),
    "knowledge/cache/lone.md": note(None, "Alone."),
    "knowledge/cache/other.md": note("shards#basics", "Another synthesis."),
    "knowledge/cache/broken-note.md": "---\nclaim: [oops\n---\n\nB\n",
    "literature/cache/paper.md": "---\nclaim: x\n---\n\nBody.\n",
    "syntheses/queues.md": QUEUES,
    "syntheses/shards.md": SHARDS,
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    for rel, text in STORE_FILES.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


OLD_STAMP = b"2026-01-01T00:00:00Z"  # the line a case stores before the call
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')
LOG_GROUP = re.compile(rb'"group": "([0-9a-f]{32})"')


@pytest.fixture(autouse=True)
def _mask_the_log_stamps_and_groups(monkeypatch):
    """The group entries and the detach line are stamped with the real clock (`MEM_TEST_CLOCK` does not pin them) and
    the group is random: each stamp must have Python's format and fall in the test's own time window, and every line
    of a call must share its group, before both are masked."""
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
            if stamp != OLD_STAMP:
                assert opened <= at <= closed, (stamp, opened, closed)
        assert b'"t": "' + world.PINNED_STAMP.encode() not in data, "the real clock is stamped"
        groups = list(dict.fromkeys(LOG_GROUP.findall(data)))
        data = LOG_STAMP.sub(b'"t": "MASKED"', data)
        for number, group in enumerate(groups):
            data = data.replace(group, b"GROUP%030d" % number)
        return data

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-structure-cli"))


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def stored(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def rename(target: str = "s:queues#basics", heading: str = "Fundamentals", *more: str) -> list[str]:
    return ["synthesis", "rename", target, heading, *more]


def remove(target: str = "s:queues#basics") -> list[str]:
    return ["synthesis", "remove", target]


def detach(note_name: str = "lru") -> list[str]:
    return ["synthesis", "detach", note_name]


def run_one(rig, args, **options):
    lone, _, machine, tmp_path = rig
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


def refused(rig, args, **options):
    """The binary answers a refusal of Python's itself: same code, output and files as Python, an error line."""
    code, out, err = run_one(rig, args, **options)
    assert code != 0 and not out and err.startswith("mem: "), (code, out, err)
    return code, err


def defers(rig, args, *, oracle=True, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0, (args, code, err)


def read(rig, rel: str) -> str:
    return (store_of(rig[3] / "m") / rel).read_text("utf-8")


# --- rename --------------------------------------------------------------------------------------------------------


def test_a_section_is_renamed_and_its_notes_follow_in_path_order(rig):
    code, out, err = run_one(rig, rename())
    assert (code, err) == (0, "")
    assert out == (
        "s:queues#fundamentals\trenamed from basics\n"
        "lru\tpart of s:queues#fundamentals\n"
        "mru\tpart of s:queues#fundamentals\n"
        "arc\tpart of s:queues#fundamentals\n"
    )
    assert "\n## Fundamentals\n\nQueues order work." in read(rig, "syntheses/queues.md")
    # the hash stays, so a stale note stays listed
    text = read(rig, "knowledge/cache/lru.md")
    assert 'part_of: queues#fundamentals\npart_of_hash: "u:0123456789"' in text
    assert 'part_of: "shards#basics"' in read(rig, "knowledge/cache/other.md")
    assert '"action": "rename", "handle": "syntheses/queues.md", "group": ' in read(
        rig, ".curation-log"
    )
    assert '"cmd": "synthesis", "action": "rename"' in (
        rig[3] / "m" / "home" / "data" / "usage" / "log.jsonl"
    ).read_text("utf-8")


@pytest.mark.parametrize(
    ("args", "name"),
    [
        (rename("s:queues#basics", "  The   Basics  "), "extra-spaces"),
        (rename("s:queues#basics", "BASICS!"), "same-handle-new-title"),
        (rename("s:queues#last", "Closing words"), "last-section"),
        (rename("s:queues#cited", "Cited", "--owner-approved"), "approved-after"),
        (["synthesis", "rename", "--owner-approved", "s:queues#cited", "Quoted"], "approved-first"),
        (rename("s:queues#cited", "a: b # c"), "a-heading-with-yaml-marks"),
        (rename("queues#cited", "Cited too"), "no-prefix"),
        (rename("s:shards#basics", "Splits"), "a-section-of-another-synthesis"),
        (rename("s:queues#last", "x"), "a-one-letter-heading"),
        (
            rename("s:queues#cited", "Cited", "--owner-approved", "--owner-approved"),
            "approval-repeated",
        ),
    ],
    ids=lambda v: v if isinstance(v, str) else "",
)
def test_every_shape_of_a_rename_is_written_as_python_writes_it(args, name, rig):
    code, _, err = run_one(rig, args)
    assert code == 0, (name, err)


def test_a_part_that_no_note_follows_is_renamed_alone(rig):
    code, out, _ = run_one(rig, rename("s:queues#last", "Closing"))
    assert (code, out) == (0, "s:queues#closing\trenamed from last\n")


REFUSED = {
    "no-synthesis": rename("s:none#basics"),
    "no-section": rename("s:queues#none"),
    "no-section-given": rename("s:queues"),
    "the-summary": rename("s:queues#summary"),
    "a-taken-handle": rename("s:queues#basics", "Cited"),
    "the-summary-handle": rename("s:queues#basics", "Summary"),
    "a-heading-with-no-letters": rename("s:queues#basics", "!!!"),
    "an-empty-heading": rename("s:queues#basics", ""),
    "an-empty-section": rename("s:queues#"),
    "a-handle-that-is-no-handle": rename("s:Queues#basics"),
    "remove-no-synthesis": remove("s:none#hot-path"),
    "remove-no-section": remove("s:queues#none"),
    "remove-no-section-given": remove("s:queues"),
    "remove-the-summary": remove("s:queues#summary"),
    "detach-no-note": detach("nothing"),
    "detach-no-note-given": detach(""),
    "detach-not-part": detach("lone"),
    "detach-ambiguous": detach("c"),
    "detach-a-literature-note-without-a-link": detach("paper"),
    "detach-a-path-that-is-no-note": detach("syntheses/queues.md"),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_of_python_is_answered_with_its_words_and_nothing_is_written(case, rig):
    refused(rig, REFUSED[case])


def test_the_words_of_the_main_refusals(rig):
    assert refused(rig, rename("s:queues#none")) == (2, "mem: no section 'none' in s:queues\n")
    assert refused(rig, remove("s:queues#summary")) == (
        2,
        "mem: the summary cannot be renamed or removed\n",
    )
    assert refused(rig, detach("lone"))[1] == "mem: lone is not part of a synthesis\n"
    assert refused(rig, rename("s:queues"))[1] == (
        "mem: rename takes s:<handle>#<section handle>\n"
    )


def test_a_repeated_heading_is_refused(rig):
    text = QUEUES + "\n## Basics\n\nAgain.\n"
    code, err = refused(rig, rename(), setup=stored("syntheses/queues.md", text))
    assert code == 2 and "is repeated in s:queues: rename one heading by hand" in err
    refused(rig, remove(), setup=stored("syntheses/queues.md", text))


def test_a_synthesis_that_does_not_load_is_refused_with_the_error_python_gives(rig):
    text = QUEUES.replace("## Summary", "## Overview")
    code, err = refused(rig, rename(), setup=stored("syntheses/queues.md", text))
    assert code == 2 and err.startswith("mem: queues.md: ValueError: ")
    refused(rig, remove(), setup=stored("syntheses/queues.md", "no frontmatter\n"))


@pytest.mark.parametrize(
    ("heading", "setup"),
    [
        ("ghp_" + "a" * 36, None),
        ("password: hunter2hunter2", None),
        ("zebra", lambda w: _terms(w, "zebra\n")),
        ("zebra", lambda w: _terms(w, "soft: zebra\n")),
    ],
    ids=["token", "password", "hard-term", "soft-term"],
)
def test_a_heading_with_a_secret_or_a_term_is_refused_as_python_refuses_it(heading, setup, rig):
    code, err = refused(rig, rename("s:queues#basics", heading), setup=setup)
    assert code in {4, 5}, err


def _terms(work: Path, text: str) -> None:
    path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def test_an_approved_soft_term_goes_through(rig):
    code, _, err = run_one(
        rig,
        rename("s:queues#basics", "A zebra", "--owner-approved"),
        setup=lambda w: _terms(w, "soft: zebra\n"),
    )
    assert code == 0, err


def test_the_forbidden_terms_list_is_made_when_there_is_none(rig):
    run_one(rig, rename())
    assert (rig[3] / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


def test_a_refusal_after_the_scans_still_makes_the_forbidden_terms_list(rig):
    refused(rig, rename("s:queues#none"))
    assert (rig[3] / "m" / "home" / "config" / "agent-memory" / "forbidden-terms").is_file()


# --- remove --------------------------------------------------------------------------------------------------------


def test_a_section_is_taken_out_and_its_notes_lose_their_link(rig):
    code, out, err = run_one(rig, remove())
    assert (code, err) == (0, "")
    assert out == (
        "s:queues#basics\tremoved\n"
        "lru\tdetached from s:queues#basics\n"
        "mru\tdetached from s:queues#basics\n"
        "arc\tdetached from s:queues#basics\n"
    )
    assert "Basics" not in read(rig, "syntheses/queues.md")
    assert "part_of" not in read(rig, "knowledge/cache/lru.md")
    assert 'part_of: "shards#basics"' in read(rig, "knowledge/cache/other.md")


@pytest.mark.parametrize(
    ("target", "text"),
    [
        ("s:queues#last", QUEUES),
        ("s:queues#last", QUEUES + "\n\n\n"),
        ("s:queues#last", QUEUES.rstrip("\n")),
        ("s:queues#cited", QUEUES),
        (
            "s:queues#cited",
            QUEUES.replace("## Cited\n\nCaches evict.\n\n", "## Cited\n\nCaches evict.\n\n\n"),
        ),
        ("s:shards#basics", SHARDS),
    ],
    ids=[
        "last",
        "last-trailing-blank-lines",
        "last-no-final-newline",
        "middle",
        "middle-spaced",
        "shards",
    ],
)
def test_the_end_of_the_file_is_as_python_leaves_it(target, text, rig):
    rel = "syntheses/" + target.split("#")[0].removeprefix("s:") + ".md"
    code, _, err = run_one(rig, remove(target), setup=stored(rel, text))
    assert code == 0, err


def test_a_part_with_no_notes_is_removed_alone(rig):
    code, out, _ = run_one(rig, remove("s:queues#last"))
    assert (code, out) == (0, "s:queues#last\tremoved\n")


# --- detach --------------------------------------------------------------------------------------------------------


def test_a_note_is_detached_with_a_log_line_and_a_usage_line(rig):
    code, out, err = run_one(rig, detach())
    assert (code, out, err) == (0, "lru\tdetached from s:queues#basics\n", "")
    assert "part_of" not in read(rig, "knowledge/cache/lru.md")
    log = read(rig, ".curation-log")
    assert '"action": "detach", "handle": "knowledge/cache/lru.md", "before": "---\\nclaim' in log
    usage = (rig[3] / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "synthesis", "action": "detach"' in usage


@pytest.mark.parametrize(
    "name",
    ["lru", "lru.md", "knowledge/cache/lru.md", "knowledge/cache/lru", "ar", "fifo", "other"],
    ids=str,
)
def test_every_way_to_name_the_note_is_written_as_python_does(name, rig):
    code, _, err = run_one(rig, detach(name))
    assert code == 0, err


def test_the_call_by_an_absolute_path_is_written_as_python_does(rig):
    path = str(store_of(rig[3] / "m") / "knowledge" / "cache" / "lru.md")
    code, _, err = run_one(rig, detach(path))
    assert code == 0, err


STORED = {
    "hash-only": note(None, extra='part_of_hash: "u:1"\n'),
    "link-only": note(None, extra='part_of: "queues#basics"\n'),
    "link-in-the-middle": note(None).replace("topics:", 'part_of: "queues#basics"\ntopics:'),
    "multi-line-link": note(None, extra="part_of:\n  - queues#basics\n"),
    "a-link-that-is-no-text": note(None, extra="part_of: 3\n"),
    "empty-body": note("queues#basics").split("---\n\n")[0] + "---\n",
    "accents": note("queues#basics", "más viejo"),
    "no-final-newline": note("queues#basics").rstrip("\n"),
}


@pytest.mark.parametrize("case", list(STORED))
def test_the_note_is_changed_as_it_was_stored(case, rig):
    run_one(rig, detach("lone"), setup=stored("knowledge/cache/lone.md", STORED[case]))


# --- the writable check and the log --------------------------------------------------------------------------------

CAN_LOCK = not sys.platform.startswith("win") and not (hasattr(os, "geteuid") and os.geteuid() == 0)
reason = "mode bits do not stop a write on Windows, nor for root"


def locked(rel: str, mode: int = stat.S_IREAD) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (store_of(work) / rel).chmod(mode)

    return setup


@pytest.mark.skipif(not CAN_LOCK, reason=reason)
@pytest.mark.parametrize(
    ("args", "rel", "message"),
    [
        (rename(), "syntheses/queues.md", "mem: not writable: queues.md\n"),
        (remove(), "knowledge/cache/mru.md", "mem: not writable: mru.md\n"),
        (detach(), "knowledge/cache/lru.md", "mem: not writable: lru.md\n"),
    ],
    ids=["synthesis", "member", "note"],
)
def test_a_file_that_cannot_be_written_is_named_and_nothing_is_written(args, rel, message, rig):
    code, err = refused(rig, args, setup=locked(rel))
    assert (code, err) == (2, message)


@pytest.mark.skipif(not CAN_LOCK, reason=reason)
def test_two_files_that_cannot_be_written_are_named_in_order(rig):
    def both(work: Path) -> None:
        locked("syntheses/queues.md")(work)
        locked("knowledge/cache/lru.md")(work)

    assert refused(rig, rename(), setup=both)[1] == "mem: not writable: queues.md, lru.md\n"


def test_the_entries_are_added_to_a_log_that_is_already_there(rig):
    old = '{"t": "2026-01-01T00:00:00Z", "action": "add", "handle": "x", "before": "y"}\n'
    run_one(rig, rename(), setup=stored(".curation-log", old))
    assert read(rig, ".curation-log").startswith(old)


def test_a_log_that_is_a_folder_goes_to_python(rig):
    def folder(work: Path) -> None:
        (store_of(work) / ".curation-log").mkdir()

    # the harness cannot read a log that is a folder, so only the binary's side is compared
    defers(rig, rename(), setup=folder, oracle=False)
    defers(rig, detach(), setup=folder, oracle=False)


# --- what the binary leaves to Python, before any write ------------------------------------------------------------

CRLF = note("queues#basics").replace("\n", "\r\n")
BOM = "﻿" + note("queues#basics")

LEFT = {
    "member-with-crlf": (rename(), stored("knowledge/cache/lru.md", CRLF)),
    "member-with-a-bom": (remove(), stored("knowledge/cache/lru.md", BOM)),
    "detach-crlf": (detach(), stored("knowledge/cache/lru.md", CRLF)),
    "detach-bom": (detach(), stored("knowledge/cache/lru.md", BOM)),
    "detach-broken-yaml": (detach("broken-note"), None),
    "heading-with-an-accent": (rename("s:queues#basics", "Fundación"), None),
    "synthesis-with-an-accent-heading": (
        rename(),
        stored("syntheses/queues.md", QUEUES.replace("## Last", "## Último")),
    ),
    "synthesis-with-crlf": (remove(), stored("syntheses/queues.md", QUEUES.replace("\n", "\r\n"))),
    "synthesis-with-broken-yaml": (
        rename(),
        stored("syntheses/queues.md", "---\ntitle: [oops\n---\n"),
    ),
    "edit": (
        ["synthesis", "edit", "s:queues#basics", "--body-file", "body.md"],
        stored("../proj/body.md", "Queues order work, always.\n"),
    ),
    "remove-approved": (["synthesis", "remove", "s:queues#basics", "--owner-approved"], None),
    "detach-approved": (["synthesis", "detach", "lru", "--owner-approved"], None),
    "rename-no-heading": (["synthesis", "rename", "s:queues#basics"], None),
    "rename-a-third-word": (rename("s:queues#basics", "X", "Y"), None),
    "rename-a-dash-heading": (rename("s:queues#basics", "-x"), None),
    "rename-help": (["synthesis", "rename", "--help"], None),
    "remove-two-words": (["synthesis", "remove", "s:queues#basics", "s:queues#last"], None),
    "detach-help": (["synthesis", "detach", "-h"], None),
    "detach-an-abbreviated-option": (["synthesis", "detach", "lru", "--own"], None),
    "rename-an-equals-option": (
        ["synthesis", "rename", "s:queues#basics", "X", "--owner-approved=1"],
        None,
    ),
}


@pytest.mark.parametrize("case", list(LEFT))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup = LEFT[case]
    defers(rig, args, setup=setup)


def test_a_store_that_is_not_marked_goes_to_python(rig):
    def unmarked(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    defers(rig, rename(), setup=unmarked)


def test_a_sandboxed_session_answers_as_python_does(rig):
    run_one(rig, rename(), env={"MEM_SANDBOX": "1"})
    run_one(rig, detach(), env={"MEM_SANDBOX": "1"})
