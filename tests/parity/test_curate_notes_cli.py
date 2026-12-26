"""Differential test of the native `mem curate --notes` against the Python launcher (Task 12h2 of the Rust port plan).

Same method as `test_synthesis_split_cli.py`: a machine (a project, a store with a topic tree, syntheses and notes
that fill every block of the queue) is built once; each case resets a copy, runs the command through `mem-py`,
resets again and runs the lone Rust binary; exit code, stdout, stderr and every file are compared. The deferral cases
show that the binary writes nothing and hands the call over: a part whose stamp needs the unit parser, a synthesis
that does not load, odd field types, no store.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest
from memory_cli.syntheses import units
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
BASICS = "Queues order work.\n\nSources: experience 2026-11-30"
QUEUES = (
    "---\ntitle: Queues\ntopics: [cache]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    f"## Summary\n\nWhat it says.\n\n## Basics\n\n{BASICS}\n\n## Last\n\nFinal words.\n"
)
LINKED = (
    "---\ntitle: Linked\ntopics: [linked]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nWhat it says.\n\n## Part\n\nSee [a note](../knowledge/linked/a.md) here.\n\n"
    "Sources: [a](../knowledge/linked/a.md)\n"
)


def note(claim: str, topics: str, **extra: str) -> str:
    fields = {
        "claim": claim,
        "topics": f"[{topics}]",
        "confidence": "high",
        "level": "basic",
        "origin": "research",
        "updated": "'2026-12-01'",
        **extra,
    }
    lines = [f"{key}: {value}" for key, value in fields.items()]
    return "\n".join(["---", *lines, "---", "", "## Claim", "", "A claim.", ""])


DISPUTE = (
    "\n  - date: '2026-12-01'\n    fact: It is false\n    source: https://example.org/x\n"
    "    quote: the quote"
)
BASICS_HASH = units.fingerprint_legacy("Queues order work.\n\nSources: experience 2026-11-30")
FILES: dict[str, str] = {
    "topics.yaml": TOPICS,
    "syntheses/queues.md": QUEUES,
    "knowledge/cache/loose-one.md": note("A loose note about cache", "cache"),
    "knowledge/cache/disputed.md": note("Disputed   claim\tabout cache", "cache", disputed=DISPUTE),
    "knowledge/queue/missing.md": note("No stamp at all", "queue", part_of="queues#basics"),
    "knowledge/queue/legacy.md": note(
        "Legacy stamp", "queue", part_of="queues#basics", part_of_hash=BASICS_HASH
    ),
    "knowledge/queue/user.md": note(
        "Unit stamp", "queue", part_of="queues#basics", part_of_hash="u:0123456789"
    ),
    "knowledge/queue/odd-part.md": note("Part gone", "queue", part_of="queues#gone"),
    "knowledge/queue/other-syn.md": note("Synthesis gone", "queue", part_of="nothing#x"),
    "knowledge/queue/replaced.md": note(
        "Superseded one", "queue", superseded_by="knowledge/queue/legacy.md"
    ),
    "knowledge/pair/apples-a.md": note("Cache entries expire after sixty seconds", "queue"),
    "knowledge/pair/apples-b.md": note("Cache entries never expire after sixty seconds", "queue"),
    "knowledge/pair/apples-c.md": note(
        "Cache entries expire after sixty seconds", "queue", distinct_from="[apples-a]"
    ),
    "literature/vault/paper.md": "---\ntitle: A paper\ntopics: [vault]\n---\n\nx\n",
    **{f"knowledge/vault/v{n}.md": note(f"Vault fact number {n}", "vault") for n in range(8)},
    **{
        f"knowledge/shard/s{n}.md": note(f"Shard fact {n}", "shard", part_of="queues#last")
        for n in range(5)
    },
}


def build(root: Path, files: dict[str, str]) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for rel, text in files.items():
        (machine.store / rel).parent.mkdir(parents=True, exist_ok=True)
        (machine.store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


NOTES = ["curate", "--notes"]


def run_one(lone, machine, tmp_path, call=None, setup=None):
    [(code, out, err)] = compare(lone, machine, tmp_path, [call or Call(NOTES)], setup)
    return code, out, err


def test_every_block_of_the_queue_is_printed_as_python_prints_it(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-notes"), FILES)
    code, out, err = run_one(lone, machine, tmp_path)
    assert (code, err) == (0, "")
    for part in (
        "notes disputed by a source",
        "not yet part of it",
        "notes older than their section",
        "say the same or the opposite?",
        "differ in: never",
        "topics with 8 notes or more and no synthesis",
        "synthesis split candidates",
    ):
        assert part in out
    assert "legacy" not in out.split("older than their section")[1].split("notes that say")[0]


def test_an_empty_queue_prints_nothing(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-notes-empty"), {})
    assert run_one(lone, machine, tmp_path) == (0, "", "")


def test_a_store_named_by_root_is_read_from_anywhere(lone, tmp_path_factory, tmp_path):
    machine = build(tmp_path_factory.mktemp("curate-notes-root"), FILES)
    call = Call(["--root", str(machine.store), *NOTES], where="elsewhere")
    run_one(lone, machine, tmp_path, call)


def test_a_store_without_topics_reads_every_topic_as_unrelated(lone, tmp_path_factory, tmp_path):
    files = {k: v for k, v in FILES.items() if k != "topics.yaml"}
    machine = build(tmp_path_factory.mktemp("curate-notes-topics"), files)
    run_one(lone, machine, tmp_path)


# --- what stays with Python ---------------------------------------------------------------------------------------


def store_file(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "store" / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


DEFERRED = {
    "a-synthesis-that-does-not-load": (
        FILES,
        store_file("syntheses/broken.md", "not a synthesis\n"),
    ),
    "a-part-of-that-is-no-text": (
        FILES,
        store_file("knowledge/odd/odd.md", note("Odd", "cache", part_of="3")),
    ),
    "topics-that-are-no-list": (
        FILES,
        store_file(
            "knowledge/odd/odd.md", note("Odd", "cache").replace("topics: [cache]", "topics: cache")
        ),
    ),
}


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("curate-notes-defer"), FILES)


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, tmp_path_factory, tmp_path
):
    files, setup = DEFERRED[case]
    machine = build(tmp_path_factory.mktemp(f"curate-notes-{case[:12]}"), files)
    calls = [Call(NOTES)]
    if case == "a-synthesis-that-does-not-load":
        answered(lone, machine, tmp_path, calls[0], setup, 0, "notes disputed")
        return
    compare(beside, machine, tmp_path / "beside", calls, setup)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, calls)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0


@pytest.mark.parametrize("code", [False, True], ids=["text", "code"])
@pytest.mark.parametrize("stamp", ["a" * 10, "u:" + "0" * 10], ids=["plain", "unit"])
def test_a_stamp_on_a_part_with_links_is_judged_as_python_judges_it(
    stamp, code, lone, tmp_path_factory, tmp_path
):
    linked = LINKED.replace(") here.", ") `here`.") if code else LINKED
    files = {**FILES, "syntheses/linked.md": linked, "topics.yaml": TOPICS + "linked: {}\n"}
    machine = build(tmp_path_factory.mktemp("curate-notes-stamp"), files)
    setup = store_file(
        "knowledge/linked/a.md",
        note("Linked", "linked", part_of="linked#part", part_of_hash=stamp),
    )
    code, out, err = run_one(lone, machine, tmp_path, setup=setup)
    assert (code, err) == (0, "") and "s:linked#part" in out


@pytest.mark.parametrize("closer", ["\u201d", "\u00bb"], ids=["curly-quote", "guillemet"])
@pytest.mark.parametrize("unit", [True, False], ids=["unit", "whole-part"])
def test_a_current_stamp_after_a_closing_quote_is_read_as_python_reads_it(
    closer, unit, lone, tmp_path_factory, tmp_path
):
    """The closers after a sentence's full stop decide where a unit ends, so they change both stamps."""
    part = f"It is done.{closer} [a note](../knowledge/linked/a.md)\n\nSources: [a](../knowledge/linked/a.md)"
    target = "../knowledge/linked/a.md"
    stamp = units.note_fingerprint(part, target) if unit else units.fingerprint(part)
    linked = LINKED.replace(
        "See [a note](../knowledge/linked/a.md) here.\n\nSources: [a](../knowledge/linked/a.md)\n",
        part + "\n",
    )
    assert linked != LINKED
    files = {**FILES, "syntheses/linked.md": linked, "topics.yaml": TOPICS + "linked: {}\n"}
    machine = build(tmp_path_factory.mktemp("curate-notes-closer"), files)
    setup = store_file(
        "knowledge/linked/a.md",
        note("Linked", "linked", part_of="linked#part", part_of_hash=stamp),
    )
    code, out, err = run_one(lone, machine, tmp_path, setup=setup)
    assert (code, err) == (0, "") and "s:linked#part" not in out


def test_an_abbreviated_notes_flag_prints_the_queue_as_python_does(
    lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-notes-abbreviated"), FILES)
    code, out, err = run_one(lone, machine, tmp_path, Call(["curate", "--note"]))
    assert (code, err) == (0, "") and out


@pytest.mark.parametrize(
    "words",
    [
        ["--notes", "--project"],
        ["--project", "--notes"],
        ["--notes", "--global"],
        ["--notes", "--done"],
        ["--done", "--notes"],
        ["--global", "--done", "--notes"],
    ],
    ids=" ".join,
)
def test_the_notes_queue_ignores_the_scope_and_the_pass_flags_as_python_does(
    words, lone, tmp_path_factory, tmp_path
):
    machine = build(tmp_path_factory.mktemp("curate-notes-flags"), FILES)
    code, out, err = run_one(lone, machine, tmp_path, Call(["curate", *words]))
    assert (code, err) == (0, "") and "notes disputed by a source" in out


def test_no_store_is_left_to_python(lone, beside, machine, tmp_path):
    for n, call in enumerate([Call(NOTES, env={"MEM_STORE": ""})]):
        compare(beside, machine, tmp_path / f"beside{n}", [call])
        work = reset(machine, tmp_path / f"lone{n}")
        before = snapshot(work)
        [(code, _, err)] = execute(lone, machine, work, [call])
        assert snapshot(work) == before
        assert "mem-py" in err and code != 0
