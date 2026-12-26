"""Differential test of the native `mem synthesis attach` against the Python launcher (Task 12d2c of the Rust port plan).

Same method as `test_synthesis_add_cli.py`: one machine (a project, a store with a topic tree, knowledge notes and
syntheses, a data folder) is built once; each case resets a copy, runs the command through `mem-py`, resets again and
runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine (notes as their canonical
tagged form, the curation log and the usage log as bytes) are compared. The native cases run a binary with no `mem-py`
beside it, so a deferral fails; the deferral cases show that the binary writes nothing and hands the call over.
Python takes no write lock for this command, so none is tested. Every refusal of Python's is the binary's own, worded as
Python words it (a note with no frontmatter after the log line Python writes first; a synthesis that does not load,
with the error Python gives it). A note Python reads other than the binary does (bytes that are not UTF-8), a synthesis whose error only Python can word (broken YAML, an accent in a heading), a
log Python cannot append to and every option are Python's.
"""

from __future__ import annotations

import datetime
import os
import re
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
from parity.odd_input_refusal import refused_naming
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
LRU = "../knowledge/cache/lru.md"
HEAD = "---\nclaim: LRU evicts the oldest.\ntopics: [cache]\nconfidence: high\nlevel: basic\norigin: research\n"
NOTE = HEAD + "updated: '2026-12-01'\n---\n\n## Claim\n\nBody.\n"
QUEUES = (
    "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    "## Basics\n\nQueues order work.\n\nSources: experience 2026-11-30\n\n"
    f"## Cited\n\nCaches evict.[LRU]({LRU})\n\nSources: [LRU]({LRU})\n\n"
    "## Last\n\nFinal words.\n\nSources: https://example.org/queues\n"
)
SHARDS = (
    "---\ntitle: Shards\ntopics: [shard]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nOnly the summary.\n"
)
STORE_FILES = {
    "knowledge/cache/lru.md": NOTE,
    "knowledge/cache/lfu.md": NOTE.replace("LRU", "LFU"),
    "knowledge/queue/lru-queue.md": NOTE,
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


OLD_STAMP = "2026-01-01T00:00:00Z"  # the line a case stores before the call
LOG_STAMP = re.compile(rb'"t": "([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)"')


@pytest.fixture(autouse=True)
def _mask_the_attach_log_stamp(monkeypatch):
    """`_attach` stamps its log line with the real clock (`edit._log_note`), which `MEM_TEST_CLOCK` does not pin: each
    stamp must have Python's format and fall in the test's own time window before it is masked."""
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
        assert b'"t": "' + world.PINNED_STAMP.encode() not in data, "the real clock is stamped"
        return LOG_STAMP.sub(b'"t": "MASKED"', data)

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-attach-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def stored(rel: str, text: str | bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode("utf-8"))

    return setup


def attach(note: str = "lru", target: str = "s:queues#basics", *more: str) -> list[str]:
    return ["synthesis", "attach", note, target, *more]


def attached(rig, args, setup=None, **options):
    lone, machine, tmp_path = rig
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- what `attach` writes ------------------------------------------------------------------------------------------


def test_a_note_is_attached_with_a_log_line_and_a_usage_line(lone, machine, tmp_path):
    code, out, err = attached((lone, machine, tmp_path), attach())
    assert (code, out, err) == (0, "lru\tpart of s:queues#basics\n", "")
    work = tmp_path / "m"
    text = (store_of(work) / "knowledge" / "cache" / "lru.md").read_text("utf-8")
    assert text.startswith(
        HEAD + 'updated: \'2026-12-01\'\npart_of: "queues#basics"\npart_of_hash: "'
    )
    log = (store_of(work) / ".curation-log").read_text("utf-8")
    assert '"action": "attach", "handle": "knowledge/cache/lru.md", "before": "---\\nclaim' in log
    usage = (work / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"cmd": "synthesis", "action": "attach"' in usage


@pytest.mark.parametrize(
    ("note", "target"),
    [
        ("lru", "s:queues#basics"),
        ("lru.md", "s:queues#last"),
        ("knowledge/cache/lru.md", "s:queues#summary"),
        ("knowledge/cache/lru", "s:shards#summary"),
        ("lru-q", "queues#basics"),
        ("lfu", "s:queues#cited"),
        ("lru", "s:queues#cited"),
    ],
    ids=str,
)
def test_every_way_to_name_the_note_and_the_section_is_written_as_python_does(
    note, target, lone, machine, tmp_path
):
    code, _, err = attached((lone, machine, tmp_path), attach(note, target))
    assert code == 0, err


ACCENTED_QUEUES = (
    QUEUES + "\n## Résumé\n\ntext\n\n## Ñandú 日本語\n\ntext\n\nSources: experience 2026-12-01\n"
    "\n## 日本語\n\ntext\n"
)


@pytest.mark.parametrize(
    "target", ["s:queues#basics", "s:queues#resume", "s:queues#nandu", "s:queues#summary"]
)
def test_a_synthesis_with_unicode_headings_takes_a_note_as_python_takes_it(
    target, lone, machine, tmp_path
):
    code, _, err = attached(
        (lone, machine, tmp_path), attach("lru", target), synthesis_is(ACCENTED_QUEUES)
    )
    assert code == 0, err


@pytest.mark.parametrize("target", ["s:queues#basics", "s:queues#cited", "s:queues#summary"])
def test_a_synthesis_with_carriage_returns_takes_a_note_as_python_takes_it(
    target, lone, machine, tmp_path
):
    r"""Python decodes the bytes and keeps the `\r` in the part's text, which the stamp then covers."""
    crlf = QUEUES.replace("\n", "\r\n").encode()
    code, _, err = attached((lone, machine, tmp_path), attach("lru", target), synthesis_is(crlf))
    assert code == 0, err


CR_NOTES = {
    "carriage-returns": NOTE.replace("\n", "\r\n").encode(),
    "byte-order-mark": b"\xef\xbb\xbf" + NOTE.encode(),
    "bom-and-carriage-returns": b"\xef\xbb\xbf" + NOTE.replace("\n", "\r\n").encode(),
    "a-lone-carriage-return": NOTE.replace("\n", "\r").encode(),
    "a-lone-carriage-return-in-the-body": NOTE.replace("Body", "Bo\rdy").encode(),
    "no-frontmatter": b"Body only.\r\n",
}


@pytest.mark.parametrize("case", list(CR_NOTES))
def test_a_note_with_carriage_returns_or_a_bom_is_attached_as_python_attaches_it(
    case, lone, machine, tmp_path
):
    """Python reads the note as `_read_text` does (LF, no mark), logs its bytes and writes it back as read."""
    setup = stored("knowledge/cache/lru.md", CR_NOTES[case])
    attached((lone, machine, tmp_path), attach(), setup)


def test_the_stamp_of_a_cited_note_is_a_note_stamp(lone, machine, tmp_path):
    attached((lone, machine, tmp_path), attach("lru", "s:queues#cited"))
    text = (store_of(tmp_path / "m") / "knowledge" / "cache" / "lru.md").read_text("utf-8")
    assert 'part_of_hash: "u:' in text


def test_the_call_by_an_absolute_path_is_written_as_python_does(lone, machine, tmp_path):
    note = str(store_of(tmp_path / "m") / "knowledge" / "cache" / "lru.md")
    code, _, err = attached((lone, machine, tmp_path), attach(note))
    assert code == 0, err


STORED = {
    "already-attached": HEAD
    + "updated: '2026-12-01'\npart_of: shards#summary\npart_of_hash: abc\n---\n\nB\n",
    "link-in-the-middle": HEAD + "part_of: shards#summary\nupdated: '2026-12-01'\n---\n\nB\n",
    "hash-only": HEAD + "updated: '2026-12-01'\npart_of_hash: u:0123456789\n---\n\nB\n",
    "multi-line-link": HEAD + "updated: '2026-12-01'\npart_of:\n  - x\n---\n\nB\n",
    "comment-and-blank": HEAD + "# a comment\n\nupdated: '2026-12-01'\n---\n\nB\n",
    "empty-body": HEAD + "updated: '2026-12-01'\n---\n",
    "no-final-newline": HEAD + "updated: '2026-12-01'\n---\n\nB",
    "accents": HEAD.replace("oldest", "más viejo") + "updated: '2026-12-01'\n---\n\nÁrbol\n",
    "no-origin": "---\nclaim: x\n---\n\nB\n",
}


@pytest.mark.parametrize("case", list(STORED))
def test_the_note_is_changed_as_it_was_stored(case, lone, machine, tmp_path):
    code, _, err = attached(
        (lone, machine, tmp_path), attach(), stored("knowledge/cache/lru.md", STORED[case])
    )
    assert code == 0, err


def test_the_log_gets_a_line_after_the_earlier_ones(lone, machine, tmp_path):
    old = f'{{"t": "{OLD_STAMP}", "action": "x", "handle": "h", "before": "b"}}\n'
    code, _, err = attached((lone, machine, tmp_path), attach(), stored(".curation-log", old))
    assert code == 0, err
    log = (store_of(tmp_path / "m") / ".curation-log").read_text("utf-8")
    assert log.startswith(old) and log.count("\n") == 2


def test_two_calls_in_a_row_attach_two_notes(lone, machine, tmp_path):
    calls = [Call(attach("lru")), Call(attach("lfu", "s:queues#last"))]
    results = compare(lone, machine, tmp_path, calls)
    assert [code for code, _, _ in results] == [0, 0]


def test_a_usage_log_that_is_turned_off_stays_empty(lone, machine, tmp_path):
    attached((lone, machine, tmp_path), attach(), env={"MEM_USAGE_LOG": "0"})
    assert not (tmp_path / "m" / "home" / "data" / "usage").exists()


def test_the_call_from_another_folder_marks_the_usage_line_outside(lone, machine, tmp_path):
    attached((lone, machine, tmp_path), attach(), where="elsewhere")
    usage = (tmp_path / "m" / "home" / "data" / "usage" / "log.jsonl").read_text("utf-8")
    assert '"outside": true' in usage


# --- what `attach` refuses in Python's words -----------------------------------------------------------------------

AMBIGUOUS = (
    "knowledge/cache/lfu.md",
    "knowledge/cache/lru.md",
    "knowledge/queue/lru-queue.md",
    "literature/cache/paper.md",
)
SECTION = "s:<handle>#<section handle>"
NOT_KNOWLEDGE = "only knowledge notes are part of a synthesis"
REFUSED = {
    "no-note": (attach("nothing"), "mem: no note nothing\n"),
    "ambiguous": (
        attach("l"),
        "ambiguous: l matches 4 notes:\n" + "".join(f"{rel}\n" for rel in AMBIGUOUS),
    ),
    "literature-note": (
        attach("paper"),
        f"mem: literature/cache/paper.md is not a knowledge note: {NOT_KNOWLEDGE}\n",
    ),
    "a-synthesis-as-the-note": (attach("queues"), "mem: no note queues\n"),
    "no-section": (
        attach("lru", "s:queues"),
        f"mem: s:queues must name an existing synthesis section: {SECTION}\n",
    ),
    "empty-section": (
        attach("lru", "s:queues#"),
        f"mem: s:queues# must name an existing synthesis section: {SECTION}\n",
    ),
    "no-synthesis": (
        attach("lru", "s:nowhere#a"),
        f"mem: s:nowhere#a must name an existing synthesis section: {SECTION}\n",
    ),
    "bad-handle": (
        attach("lru", "s:Bad Handle#a"),
        f"mem: s:Bad Handle#a must name an existing synthesis section: {SECTION}\n",
    ),
    "accent-in-the-target": (
        attach("lru", "s:queues#résumé"),
        "mem: no section résumé in s:queues\n",
    ),
    "unknown-section": (attach("lru", "s:queues#nowhere"), "mem: no section nowhere in s:queues\n"),
    "empty-note": (attach(""), "mem: no note \n"),
    "empty-target": (
        attach("lru", ""),
        f"mem:  must name an existing synthesis section: {SECTION}\n",
    ),
    "empty-name": (
        attach("lru", "#"),
        f"mem: # must name an existing synthesis section: {SECTION}\n",
    ),
}


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_refusal_is_worded_as_python_words_it_and_writes_nothing(case, lone, machine, tmp_path):
    args, want = REFUSED[case]
    before = snapshot(reset(machine, tmp_path / "m"))
    code, out, err = attached((lone, machine, tmp_path), args)
    assert (code, out, err) == (2, "", want)
    assert snapshot(tmp_path / "m") == before, "a refusal wrote something"


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    setup = options.pop("setup", None)
    oracle = options.pop("oracle", True)
    calls = [Call(args, **options)]
    if oracle:
        compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    if setup is not None:
        setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def log_is_a_folder(work: Path) -> None:
    (store_of(work) / ".curation-log").mkdir()


def log_is_a_link(work: Path) -> None:
    if os.name == "nt":
        pytest.skip("a symlink needs privileges on Windows")
    (store_of(work) / "elsewhere.log").write_text("", encoding="utf-8")
    (store_of(work) / ".curation-log").symlink_to(store_of(work) / "elsewhere.log")


def synthesis_is(text: str | bytes) -> Callable[[Path], None]:
    return stored("syntheses/queues.md", text)


DEFERRED = {
    "owner-approved": (attach("lru", "s:queues#basics", "--owner-approved"), {}),
    "help": (["synthesis", "attach", "--help"], {}),
    "no-words": (["synthesis", "attach"], {}),
    "one-word": (["synthesis", "attach", "lru"], {}),
    "three-words": (attach("lru", "s:queues#basics", "extra"), {}),
    "dash-note": (attach("-lru"), {}),
    "log-is-a-folder": (attach(), {"setup": log_is_a_folder, "oracle": False}),
}


NO_FRONTMATTER = "mem: the note has no frontmatter\n"
REFUSED_WITH_A_SETUP = {
    # Python logs the note before it finds no frontmatter to put the link in
    "no-frontmatter": (
        attach(),
        stored("knowledge/cache/lru.md", "Body only.\n"),
        NO_FRONTMATTER,
    ),
    "open-frontmatter": (
        attach(),
        stored("knowledge/cache/lru.md", "---\nclaim: x\n\nBody\n"),
        NO_FRONTMATTER,
    ),
    "synthesis-without-summary": (
        attach(),
        synthesis_is(QUEUES.replace("## Summary", "## Intro")),
        "mem: queues.md: ValueError: the first section must be `## Summary`\n",
    ),
    "synthesis-with-broken-yaml": (
        attach(),
        synthesis_is("---\ntitle: [oops\n---\n"),
        "mem: queues.md: ParserError: while parsing a flow sequence\n",
    ),
    "synthesis-without-frontmatter": (
        attach(),
        synthesis_is("## Summary\n\nx\n"),
        "mem: queues.md: ValueError: no YAML frontmatter\n",
    ),
    "synthesis-with-a-list-as-frontmatter": (
        attach(),
        synthesis_is("---\n- a\n---\n\n## Summary\n"),
        "mem: queues.md: ValueError: frontmatter is not a mapping\n",
    ),
    "synthesis-without-a-title": (
        attach(),
        synthesis_is(QUEUES.replace("title: Queues", "title: ''")),
        "mem: queues.md: ValueError: title is missing\n",
    ),
    "synthesis-with-topics-that-are-not-ids": (
        attach(),
        synthesis_is(QUEUES.replace("[queue]", "[1]")),
        "mem: queues.md: ValueError: topics must be a list of topic ids\n",
    ),
    "synthesis-without-a-date": (
        attach(),
        synthesis_is(QUEUES.replace("created: '2026-12-01'\n", "")),
        "mem: queues.md: ValueError: created must be an ISO date\n",
    ),
    "synthesis-with-a-time": (
        attach(),
        synthesis_is(QUEUES.replace("updated: 2026-12-02", "updated: 2026-12-02 10:00:00")),
        "mem: queues.md: ValueError: updated must be an ISO date\n",
    ),
}


@pytest.mark.parametrize("case", list(REFUSED_WITH_A_SETUP))
def test_a_refusal_after_the_note_is_read_is_worded_as_python_words_it(
    case, lone, machine, tmp_path
):
    args, setup, want = REFUSED_WITH_A_SETUP[case]
    code, out, err = attached((lone, machine, tmp_path), args, setup)
    assert (code, out, err) == (2, "", want)


def test_a_sandboxed_attach_writes_what_python_writes(lone, machine, tmp_path):
    code, _, _ = attached((lone, machine, tmp_path), attach(), env={"MEM_SANDBOX": "1"})
    assert code == 0


# U+209D is unassigned in Unicode 15.0 (Python 3.12 drops it from a handle) but has an NFKD in Unicode 18: the binary
# gives every OS the handle of Python 3.12. `compare` holds the files and streams equal to Python's.
NEWER_LETTER = {
    "in-the-synthesis": (
        attach(),
        {"setup": synthesis_is(QUEUES + "\n## Re\u209dume\n\ntext\n")},
        None,
    ),
    "in-the-section": (
        attach("lru", "s:queues#ruta-crtica"),
        {
            "setup": synthesis_is(
                QUEUES + "\n## Ruta cr\u209dtica\n\ntext\n\nSources: experience 2026-12-01\n"
            )
        },
        "part of s:queues#ruta-crtica\n",
    ),
}


@pytest.mark.parametrize("case", list(NEWER_LETTER))
def test_a_heading_with_a_letter_newer_than_some_pythons_is_attached_natively(
    case, lone, machine, tmp_path
):
    args, options, shown = NEWER_LETTER[case]
    setup = options.pop("setup")
    code, out, err = attached((lone, machine, tmp_path), args, setup, **options)
    assert (code, err) == (0, "")
    if shown:
        assert out.endswith(shown), out


def test_a_curation_log_that_is_a_link_is_refused_before_any_write(lone, beside, machine, tmp_path):
    """Python attaches the note and then fails on the log; a store file is a plain file on every system."""
    refused_naming((lone, beside, machine, tmp_path), attach(), log_is_a_link, ".curation-log")


ANSWERED = {
    "log-is-a-folder": (2, ".curation-log is not a regular file"),
}


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_in_attach_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, options = DEFERRED[case]
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), options.get("setup"), *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, **options)
