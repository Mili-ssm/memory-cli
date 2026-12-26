"""Differential test of the native `mem synthesis rename`, `remove` and `detach` against the Python launcher (Task
R9b2 of the Rust port plan).

Same method as `test_synthesis_attach_cli.py`: one machine (a project, a store with a topic tree, knowledge notes that
are part of sections, syntheses, a data folder) is built once; each case resets a copy, runs the command through
`mem-py`, resets again and runs the Rust binary with no `mem-py` beside it; exit code, stdout, stderr and every file
under the machine (the curation log with its stamps and group ids masked) are compared, so a deferral fails.
Every refusal of Python's is the binary's own. What stays Python's, before any write: a note that is part of the
section and has a carriage return or a byte order mark, a synthesis Python loads with an error the binary cannot tell,
a heading with an accent, a log Python cannot append to and what argparse answers. `synthesis refs` and `edit` (Task
R9c) are compared below: the proposals, the units, the guards, the stamps of the notes that stay current. The rollback after a file that cannot be written is the unit test of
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
FACTS = (
    "Caches evict old entries. [lru](../knowledge/cache/ref-a.md) Queues order the waiting work. "
    "Shards split the keys. [mru](../knowledge/cache/ref-b.md)\n\n"
    "Sources: [lru](../knowledge/cache/ref-a.md), [mru](../knowledge/cache/ref-b.md), "
    "[arc](../knowledge/cache/ref-c.md)"
)
UNITS = (
    "---\ntitle: Units\ntopics: [vault]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nUnits.\n\n"
    f"## Facts\n\n{FACTS}\n\n"
    "## Loose\n\nCaches evict old entries. [lru](../knowledge/cache/ref-a.md)\n\n"
    "Sources: [mru](../knowledge/cache/ref-b.md)\n\n"
    "## Table\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\nSources: [arc](../knowledge/cache/ref-c.md)\n"
)


def member(name: str, part_of: str, stamp: str) -> str:
    return (
        f"---\nclaim: {name}\ntopics: [cache]\nconfidence: high\nlevel: basic\norigin: research\n"
        f"updated: '2026-12-01'\npart_of: {part_of}\npart_of_hash: {stamp}\n---\n\n## Claim\n\nBody.\n"
    )


def stamp_of(text: str, name: str) -> str:
    """The `part_of_hash` of the note `name` in the part `text`, as Python stamps it."""
    from memory_cli.syntheses import units  # ruff: ignore[import-outside-top-level]

    return units.note_fingerprint(text, f"../knowledge/cache/{name}.md")


STORE_FILES = {
    # the notes of the part `units#facts`: one current, one stale, one that no unit cites
    "knowledge/cache/ref-a.md": member("A", "units#facts", stamp_of(FACTS, "ref-a")),
    "knowledge/cache/ref-b.md": member("B", "units#facts", "u:0000000000"),
    "knowledge/cache/ref-c.md": member("C", "units#facts", stamp_of(FACTS, "ref-c")),
    "syntheses/units.md": UNITS,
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
        # the log of the synthesis folder (`add`, `append`, `edit`) is stamped with the pinned clock: compared as it is
        if (
            path.name != ".curation-log"
            or path.parent.name == "syntheses"
            or not isinstance(data, bytes)
        ):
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
    assert handed_over(args, code, err), (args, code, err)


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
        (rename("s:queues#basics", "Fundación"), "an-accent"),
        (rename("s:queues#basics", "Ñandú ü 😀"), "accents-and-an-emoji"),
        (rename("s:queues#basics", "Straße İstanbul ǅ"), "letters-whose-case-and-nfkd-are-special"),
        (
            rename("s:queues#basics", "\uff22\uff21\uff33\uff29\uff23\uff33"),
            "full-width-letters-of-the-same-handle",
        ),
        (rename("s:queues#last", "Último 日本語"), "han-characters-beside-letters"),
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


UNICODE_QUEUES = QUEUES.replace("## Last", "## Año nuevo").replace("## Cited", "## Résumé") + (
    "\n## Ñandú ü\n\nText.\n\n## \uff37\uff29\uff24\uff25 😀\n\nText.\n"
    "\n## Pla\u0131 \u00df \ufb01 e\u0301 \u0130\n\nText.\n"
)


@pytest.mark.parametrize(
    ("heading", "message"),
    [
        ("日本語", "the heading has no letters or digits"),
        ("😀", "the heading has no letters or digits"),
        ("\u0131", "the heading has no letters or digits"),
        ("\u00df", "the heading has no letters or digits"),
        ("\u0301", "the heading has no letters or digits"),
        ("PLA\u0131 \u00df FI \u00c9 I", "a section with the handle 'pla-fi-e-i' already exists"),
        ("RESUME", "a section with the handle 'resume' already exists"),
        ("résumé", "a section with the handle 'resume' already exists"),
        ("NANDU U", "a section with the handle 'nandu-u' already exists"),
        ("Wide", "a section with the handle 'wide' already exists"),
    ],
)
def test_a_heading_is_judged_by_its_handle_as_python_judges_it(heading, message, rig):
    setup = stored("syntheses/queues.md", UNICODE_QUEUES)
    _, err = refused(rig, rename("s:queues#basics", heading), setup=setup)
    assert message in err


@pytest.mark.parametrize("target", ["resume", "ano-nuevo", "nandu-u", "wide", "pla-fi-e-i"])
def test_a_synthesis_with_unicode_headings_is_changed_as_python_changes_it(target, rig):
    setup = stored("syntheses/queues.md", UNICODE_QUEUES)
    run_one(rig, rename(f"s:queues#{target}", "Último"), setup=setup)
    run_one(rig, remove(f"s:queues#{target}"), setup=setup)


def test_a_synthesis_that_does_not_load_is_refused_with_the_error_python_gives(rig):
    text = QUEUES.replace("## Summary", "## Overview")
    code, err = refused(rig, rename(), setup=stored("syntheses/queues.md", text))
    assert code == 2 and err.startswith("mem: queues.md: ValueError: ")
    refused(rig, remove(), setup=stored("syntheses/queues.md", "no frontmatter\n"))


def test_a_synthesis_with_broken_yaml_is_refused_with_its_error(rig):
    setup = stored("syntheses/queues.md", "---\ntitle: [oops\n---\n")
    _, err = refused(rig, rename(), setup=setup)
    assert err == "mem: queues.md: ParserError: while parsing a flow sequence\n"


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


def test_a_log_that_is_a_folder_is_refused(rig):
    def folder(work: Path) -> None:
        (store_of(work) / ".curation-log").mkdir()

    lone, _, machine, tmp_path = rig
    for args in (rename(), detach()):
        answered(lone, machine, tmp_path, Call(args), folder, 2, "is not a regular file")


# --- what the binary leaves to Python, before any write ------------------------------------------------------------

CRLF = note("queues#basics").replace("\n", "\r\n")
BOM = "﻿" + note("queues#basics")
LONE_CR = note("queues#basics").replace("\n", "\r")
LONE_CR_HEAD = note("queues#basics").replace("confidence: high\n", "confidence: high\r")
LONE_CR_BODY = note("queues#basics").replace("Body.", "Bo\rdy.")

LEFT = {
    "detach-a-lone-cr-file": (detach(), stored("knowledge/cache/lru.md", LONE_CR)),
    "member-with-a-lone-cr-in-its-frontmatter": (
        rename(),
        stored("knowledge/cache/lru.md", LONE_CR_HEAD),
    ),
    "detach-broken-yaml": (detach("broken-note"), None),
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


# Python reads a note's bytes as they are: the BOM and a CRLF in the frontmatter do not hide `part_of`, a BOM is kept
# by the edit and a carriage return anywhere in a note it has to edit is refused (`edit._lf`)
READ_AS_STORED = {
    "crlf": CRLF,
    "lone-cr-in-the-body": LONE_CR_BODY,
    "crlf-in-the-body-only": note("queues#basics").replace("Body.\n", "Body.\r\n"),
    "bom": BOM,
    "bom-and-crlf": "\ufeff" + CRLF,
}


@pytest.mark.parametrize("case", list(READ_AS_STORED))
@pytest.mark.parametrize("args", [rename(), remove(), detach()], ids=["rename", "remove", "detach"])
def test_a_note_with_carriage_returns_or_a_bom_is_read_and_edited_as_python_does(args, case, rig):
    run_one(rig, args, setup=stored("knowledge/cache/lru.md", READ_AS_STORED[case]))


@pytest.mark.parametrize("args", [rename(), remove()], ids=["rename", "remove"])
def test_a_note_outside_the_synthesis_with_a_lone_cr_in_its_frontmatter_is_skipped_natively(
    args, rig
):
    other = note(None, "Queues drain.").replace("confidence: high\n", "confidence: high\r")
    run_one(rig, args, setup=stored("knowledge/queue/drain.md", other))


def test_a_bom_note_keeps_its_bom_and_a_crlf_note_is_refused_with_its_words(rig):
    run_one(rig, detach(), setup=stored("knowledge/cache/lru.md", BOM))
    assert read(rig, "knowledge/cache/lru.md").startswith("\ufeff---\n")
    _, err = refused(rig, detach(), setup=stored("knowledge/cache/lru.md", CRLF))
    assert err == "mem: knowledge/cache/lru.md has CRLF line ends: convert it to LF first\n"


CR_SYNTHESES = {
    "crlf": QUEUES.replace("\n", "\r\n"),
    "bom-and-crlf": "\ufeff" + QUEUES.replace("\n", "\r\n"),
    "crlf-in-the-body-only": QUEUES.replace("\n\n## ", "\r\n\r\n## "),
    "crlf-without-a-final-newline": QUEUES.replace("\n", "\r\n").rstrip("\r\n"),
    "lone-cr-in-a-part": QUEUES.replace("Final words.", "Final\rwords."),
}


@pytest.mark.parametrize("case", list(CR_SYNTHESES))
@pytest.mark.parametrize(
    "args",
    [rename(), remove(), remove("s:queues#last"), rename("s:queues#last", "Newest")],
    ids=["rename", "remove", "remove-last", "rename-last"],
)
def test_a_synthesis_with_carriage_returns_is_changed_as_python_changes_it(args, case, rig):
    run_one(rig, args, setup=stored("syntheses/queues.md", CR_SYNTHESES[case]))


@pytest.mark.parametrize("args", [rename(), remove()], ids=["rename", "remove"])
def test_a_synthesis_with_a_byte_order_mark_is_changed_as_python_changes_it(args, rig):
    run_one(rig, args, setup=stored("syntheses/queues.md", "\ufeff" + QUEUES))
    assert read(rig, "syntheses/queues.md").startswith("\ufeff---\n")


def test_a_crlf_note_that_is_not_a_member_does_not_stop_the_section(rig):
    run_one(
        rig,
        rename(),
        setup=stored("knowledge/cache/other.md", CRLF.replace("queues#basics", "x#y")),
    )


ANSWERED = {
    "detach-a-lone-cr-file": (2, "knowledge/cache/lru.md: its frontmatter cannot be edited"),
    "detach-broken-yaml": (2, "knowledge/cache/broken-note.md: its frontmatter cannot be edited"),
    "member-with-a-lone-cr-in-its-frontmatter": (2, "knowledge/cache/lru.md has CRLF line ends"),
}


@pytest.mark.parametrize("case", list(LEFT))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, rig):
    args, setup = LEFT[case]
    if case in ANSWERED:
        lone, _, machine, tmp_path = rig
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[case])
        return
    defers(rig, args, setup=setup)


def test_a_store_that_is_not_marked_is_refused_as_python_refuses_it(rig):
    def unmarked(work: Path) -> None:
        (store_of(work) / "mem-store.yaml").unlink()

    assert refused(rig, rename(), setup=unmarked) == (
        2,
        'mem: synthesis writes to the store, which is read-only: it has no mem-store.yaml (create a store with "mem init").\n',
    )


def test_a_store_folder_that_does_not_exist_is_refused_as_python_refuses_it(rig):
    code, err = refused(rig, ["--root", "NOWHERE", *rename()])
    assert code == 2 and err.startswith("mem: the store folder does not exist: ")


def test_a_sandboxed_session_answers_as_python_does(rig):
    run_one(rig, rename(), env={"MEM_SANDBOX": "1"})
    run_one(rig, detach(), env={"MEM_SANDBOX": "1"})


# --- refs and edit (Task R9c) ----------------------------------------------------------------------------------------

LRU, MRU, ARC = (
    "../knowledge/cache/ref-a.md",
    "../knowledge/cache/ref-b.md",
    "../knowledge/cache/ref-c.md",
)


def refs(*lines: str, target: str = "s:units", file: str = "proposals.txt"):
    """The args of `synthesis refs` and the setup that writes the proposals file."""

    def setup(work: Path) -> None:
        (work / "home" / "proj" / "proposals.txt").write_text(
            "\n".join(lines) + "\n", encoding="utf-8", newline="\n"
        )

    return ["synthesis", "refs", target, "--file", file], setup


def edit(body: str, *more: str, target: str = "s:units#facts"):
    def setup(work: Path) -> None:
        (work / "home" / "proj" / "body.md").write_text(body, encoding="utf-8", newline="\n")

    return ["synthesis", "edit", target, "--body-file", "body.md", *more], setup


def body_of(part: str, sources: str = f"Sources: [lru]({LRU}), [mru]({MRU}), [arc]({ARC})") -> str:
    return f"{part}\n\n{sources}\n"


UNCHANGED = body_of(
    f"Caches evict old entries. [lru]({LRU}) Queues order the waiting work. Shards split the keys. [mru]({MRU})"
)

REFS_APPLIED = {
    "add-to-a-bare-unit": [f"facts | 2 | add {LRU}"],
    "add-and-remove": [
        f"facts | 2 | add {ARC}",
        f"facts | 1 | remove {LRU}",
        f"facts | 3 | remove {MRU}",
    ],
    "two-adds-to-one-unit-keep-their-order": [f"facts | 2 | add {ARC}", f"facts | 2 | add {LRU}"],
    "remove-the-last-reference-of-a-run": [f"facts | 3 | remove {MRU}"],
    "a-comment-and-blank-lines": ["# facts", "", f"  facts | 2 | add {MRU}  "],
    "two-parts-one-call": [f"facts | 2 | add {ARC}", f"loose | 1 | add {MRU}"],
    "a-spelling-of-the-target": ["facts | 2 | add ../knowledge/./cache/ref-c.md"],
}
REFS_REFUSED = {
    "unit-already-carries": [f"facts | 1 | add {LRU}"],
    "unit-does-not-carry": [f"facts | 2 | remove {LRU}"],
    "no-such-unit": [f"facts | 9 | add {LRU}", "facts | 0 | add " + MRU],
    "not-on-the-sources-line": ["facts | 2 | add ../knowledge/cache/ref-z.md"],
    "the-same-change-twice": [f"facts | 2 | add {ARC}", f"facts | 2 | add {ARC}"],
    "a-table-row": [f"table | 1 | add {ARC}"],
    "the-summary": [f"summary | 1 | add {LRU}"],
    "no-such-section": [f"nothing | 1 | add {LRU}"],
    "malformed-lines": [
        "facts | x | add y",
        "facts | 1 | drop y",
        "facts | 1 | add",
        "just words",
        "a | b",
    ],
    "mixed-outcomes": [
        f"facts | 2 | add {ARC}",
        f"facts | 1 | add {LRU}",
        "bad line",
        f"loose | 4 | add {MRU}",
    ],
    "a-big-unit-number": [f"facts | 0002 | add {ARC}", "facts | 99999999999999999 | add " + ARC],
    "an-orphan-made-by-the-edit": [f"loose | 1 | remove {LRU}"],
}
REFS_NATIVE = {**REFS_APPLIED, **REFS_REFUSED}


@pytest.mark.parametrize("case", list(REFS_NATIVE))
def test_refs_answers_and_writes_as_python_does(case, rig):
    args, setup = refs(*REFS_NATIVE[case])
    _, out, err = run_one(rig, args, setup=setup)
    assert out or err, case


def test_a_reference_is_added_and_the_current_note_follows_the_part(rig):
    args, setup = refs(f"facts | 2 | add {ARC}", f"facts | 1 | remove {LRU}")
    code, out, err = run_one(rig, args, setup=setup)
    assert (code, err) == (0, "")
    assert out == (
        "s:units#facts: added 1, removed 1, refused 0\ns:units: added 1, removed 1, refused 0\n"
    )
    text = read(rig, "syntheses/units.md")
    assert f"Queues order the waiting work. [arc]({ARC}) Shards" in text
    assert "Caches evict old entries. Queues" in text
    assert "updated: '" in text
    log = read(rig, ".curation-log")
    assert log.count('"action": "refs"') == 3  # the synthesis and the two notes that were current


def test_nothing_applied_prints_the_counts_and_writes_nothing(rig):
    args, setup = refs(f"facts | 1 | add {LRU}")
    code, out, err = run_one(rig, args, setup=setup)
    assert (code, err) == (0, "")
    assert out.endswith("s:units: added 0, removed 0, refused 1\n")
    assert not (rig[3] / "m" / "home" / "store" / ".curation-log").exists()


@pytest.mark.parametrize(
    ("args", "setup"),
    [
        (["synthesis", "refs", "s:none", "--file", "proposals.txt"], refs("x")[1]),
        (["synthesis", "refs", "s:units#facts", "--file", "proposals.txt"], refs("x")[1]),
        (["synthesis", "refs", "s:units", "--file", "missing.txt"], None),
        (["synthesis", "refs", "s:units", "--file", "."], None),
        (refs("", "# only comments")[0], refs("", "# only comments")[1]),
    ],
    ids=["no-synthesis", "a-section-given", "missing-file", "a-folder", "no-proposal"],
)
def test_refs_refuses_before_any_change_as_python_does(args, setup, rig):
    code, out, err = run_one(rig, args, setup=setup)
    assert code != 0 and err.startswith("mem: ") and not out


@pytest.mark.parametrize(
    "text",
    [UNITS.replace("\n", "\r\n"), UNITS.replace("Caches evict", "Caches\revict")],
    ids=["crlf", "lone-cr-in-a-part"],
)
def test_refs_refuses_a_synthesis_with_carriage_returns(text, rig):
    args, proposals = refs(f"facts | 2 | add {ARC}")

    def setup(work: Path) -> None:
        proposals(work)
        stored("syntheses/units.md", text)(work)

    _, err = refused(rig, args, setup=setup)
    assert err == "mem: units.md has CRLF line ends: convert it to LF first\n"


def test_a_proposal_that_would_break_the_part_is_refused_alone(rig):
    # a part whose only listed note is removed from the Sources line by nothing: the checks refuse nothing here, so
    # the shape that breaks it is a reference to a note the part lists but the store lacks
    broken = (
        "## Facts\n\nOne fact stands here. Another fact stands too.\n\n"
        f"Sources: [lru]({LRU}), [gone](../knowledge/cache/gone.md)\n"
    )

    def setup(work: Path) -> None:
        path = store_of(work) / "syntheses" / "units.md"
        text = path.read_text("utf-8")
        head = text[: text.index("## Facts")]
        path.write_text(head + broken, encoding="utf-8", newline="\n")
        refs(f"facts | 1 | add {LRU}", "facts | 2 | add ../knowledge/cache/gone.md")[1](work)

    args = ["synthesis", "refs", "s:units", "--file", "proposals.txt"]
    code, out, _ = run_one(rig, args, setup=setup)
    assert code == 0 and "refused" in out


# --- edit ---------------------------------------------------------------------------------------------------------

EDITED = {
    "a-body-change-keeps-the-section": edit(
        body_of(
            "Queues order work, always and in a fixed order.", "Sources: experience 2026-11-30"
        ),
        target="s:queues#basics",
    ),
    "a-body-with-code": edit(
        body_of("A fact with `code` stands here.", "Sources: experience 2026-11-30"),
        target="s:queues#basics",
    ),
    "the-summary": edit("What it says, said again.\n", target="s:queues#summary"),
    "a-part-with-its-references-kept": edit(
        UNCHANGED.replace("Queues order the waiting", "Queues order all the waiting")
    ),
    "a-sentence-added": edit(
        UNCHANGED.replace(
            "Shards split the keys.", "Shards split the keys. A new sentence stands here."
        )
    ),
    "approved": edit(UNCHANGED, "--owner-approved"),
    "both-guards-lifted": edit(UNCHANGED, "--shrink", "--drop-references"),
}
EDIT_REFUSED = {
    "shrink": edit(body_of("Queues.", "Sources: experience 2026-11-30"), target="s:queues#basics"),
    "references-dropped": edit(UNCHANGED.replace(f" [lru]({LRU})", "")),
    "a-link-dropped-from-the-sources": edit(UNCHANGED.replace(f", [arc]({ARC})", "")),
    "shown-text": edit(
        f"Caches evict old entries. [lru]\n\nSources: [mru]({MRU})\n", target="s:units#loose"
    ),
    "number-in-the-text": edit(
        body_of("Caches evict old entries. [1] Queues order the waiting work.")
    ),
    "a-source-that-does-not-resolve": edit(
        body_of("A long enough fact stands here.", "Sources: [x](../knowledge/cache/nope.md)")
    ),
    "an-unlisted-reference": edit(
        body_of(f"A fact stands. [arc]({ARC})", f"Sources: [lru]({LRU})")
    ),
    "no-sources-line": edit("Queues order the waiting work.\n"),
    "an-empty-body": edit(""),
    "a-heading-inside": edit(
        "## Other\n\nText.\n\nSources: experience 2026-11-30\n", target="s:queues#basics"
    ),
    "a-frontmatter-fence": edit("---\nx: 1\n---\n"),
    "no-section-given": edit(UNCHANGED, target="s:units"),
    "no-such-section": edit(UNCHANGED, target="s:units#none"),
    "no-such-synthesis": edit(UNCHANGED, target="s:none#facts"),
}
EDIT_NATIVE = {**EDITED, **EDIT_REFUSED}


# a sentence whose last line opens with `Sources:` inside the part: the unit holds a Sources line
GLUED = (
    f"Caches evict old entries. [lru]({LRU})\nSources: [mru]({MRU}) stays noted here. [arc]({ARC})\n\n"
    f"Sources: [lru]({LRU}), [mru]({MRU}), [arc]({ARC})\n"
)


@pytest.mark.parametrize(
    "new_body",
    [
        GLUED.replace("evict old", "evict the old"),
        "Caches evict old entries. [lru]\nSources: [2] [mru] stays noted here. [3]\n\nSources: [arc]\n",
    ],
    ids=["a-real-edit", "the-readers-form-is-refused"],
)
def test_a_unit_that_holds_a_sources_line_is_judged_as_python_does(new_body, rig):
    args, edit_setup = edit(new_body)

    def setup(work: Path) -> None:
        path = store_of(work) / "syntheses" / "units.md"
        text = path.read_text("utf-8")
        start, end = text.index("## Facts"), text.index("## Loose")
        path.write_text(
            f"{text[:start]}## Facts\n\n{GLUED}\n{text[end:]}", encoding="utf-8", newline="\n"
        )
        edit_setup(work)

    _, out, err = run_one(rig, args, setup=setup)
    assert out or err


@pytest.mark.parametrize("case", list(EDIT_NATIVE))
def test_edit_answers_and_writes_as_python_does(case, rig):
    args, setup = EDIT_NATIVE[case]
    _, out, err = run_one(rig, args, setup=setup)
    assert out or err, case


def test_an_edit_replaces_the_part_and_keeps_the_rest(rig):
    args, setup = edit(
        body_of(
            "Queues order work, always and in a fixed order.", "Sources: experience 2026-11-30"
        ),
        target="s:queues#basics",
    )
    code, out, err = run_one(rig, args, setup=setup)
    assert (code, out, err) == (0, "s:queues#basics\tedited\n", "")
    text = read(rig, "syntheses/queues.md")
    assert "## Basics\n\nQueues order work, always and in a fixed order." in text
    assert "## Cited\n\nCaches evict." in text


def test_a_shrinking_edit_needs_the_flag_and_says_what_it_drops(rig):
    args, setup = EDIT_REFUSED["shrink"]
    code, _, err = run_one(rig, args, setup=setup)
    assert code != 0 and "the new text drops" in err and "use --shrink" in err


def test_the_guards_say_which_reference_or_text_they_found(rig):
    args, setup = EDIT_REFUSED["references-dropped"]
    _, _, err = run_one(rig, args, setup=setup)
    assert (
        "drops the reference ../knowledge/cache/ref-a.md from a sentence it keeps unchanged (unit 1"
        in err
    )
    args, setup = EDIT_REFUSED["shown-text"]
    _, _, err = run_one(rig, args, setup=setup)
    assert "only the number or label of a reference of the stored part (unit 1" in err


LEFT_TO_PYTHON = {
    "refs-in-a-part-with-code": refs(f"facts | 2 | add {LRU}"),
}


ANSWERED_CODE = {
    "refs-in-a-part-with-code": (
        0,
        "added 1",
        {"home/store/syntheses/units.md": f"Queues `order` the waiting work. [lru]({LRU})"},
    ),
}


@pytest.mark.parametrize("case", list(LEFT_TO_PYTHON))
def test_a_part_with_code_is_left_to_python_before_any_write(case, rig):
    args, setup = LEFT_TO_PYTHON[case]

    def prepare(work: Path) -> None:
        if case.startswith("refs"):
            path = store_of(work) / "syntheses" / "units.md"
            path.write_text(
                path.read_text("utf-8").replace(
                    "Queues order the waiting", "Queues `order` the waiting"
                ),
                encoding="utf-8",
                newline="\n",
            )
        setup(work)

    if case in ANSWERED_CODE:
        lone, _, machine, tmp_path = rig
        answered(lone, machine, tmp_path, Call(args), prepare, *ANSWERED_CODE[case])
        return
    defers(rig, args, setup=prepare)
