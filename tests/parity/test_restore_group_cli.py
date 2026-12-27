"""Differential test of the native undo of a group action by `mem restore` against the Python launcher.

A rename logs every file it touches (the note, the listings, the files it rewrote) under one `group`; `mem restore` of
a note or a synthesis whose newest change is such a group puts every file back, or refuses when one changed since.
One machine (a store with a topic tree, linked notes, generated indexes and a sources folder) is built once; each case
resets a copy and runs a rename and a restore through `mem-py`, resets it again and runs the Rust binary. Compared:
exit code, both streams and every file under the machine (the log with the times, the group ids and the undo keys
masked: they come from the real clock and a random id, so they differ by run). The native cases run a binary with no
`mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes nothing and hands the call over.
"""

from __future__ import annotations

import hashlib
import json
import re
from typing import TYPE_CHECKING

import parity.write_cli_world as world
import pytest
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

TOPICS = "cache: {}\nqueue: {parent: cache}\n"
TOKEN = "knowledge/cache/retry-with-a-token.md"
QUEUES = "knowledge/queue/queues-need-limits.md"
README = "knowledge/cache/README.md"
MASKED_VALUES = re.compile(rb'"(?:t|undone)": "[^"]*"|"group": "[0-9a-f]{32}"')
SYNTHESIS = "---\ntitle: Topic one\n---\n\n## Summary\n\nNow.\n"
OLD_SYNTHESIS = SYNTHESIS.replace("Now.", "Before.")


def knowledge(claim: str, topic: str = "cache", body: str = "Body.\n") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [{topic}]\nconfidence: high\nlevel: basic\norigin: research\n"
        f"updated: '2026-12-01'\n---\n\n## Claim\n\n{body}"
    )


STORE_FILES = {
    "mem-store.yaml": "{}\n",
    "topics.yaml": TOPICS,
    TOKEN: knowledge("Retry the cache queue with a token", body="Retry with a token.\n"),
    "knowledge/cache/lru-evicts.md": knowledge("LRU evicts the oldest"),
    QUEUES: knowledge(
        "A queue without a limit grows",
        "queue",
        "See [the token note](../cache/retry-with-a-token.md).\n",
    ),
    "knowledge/queue/lonely-note.md": knowledge("Nothing links here", "queue"),
    ".sources/retry-with-a-token/paper.txt": "a copy\n",
    "syntheses/topic-one.md": SYNTHESIS,
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    machine.store.mkdir(parents=True)
    for rel, text in STORE_FILES.items():
        (machine.store / rel).parent.mkdir(parents=True, exist_ok=True)
        (machine.store / rel).write_text(text, encoding="utf-8", newline="\n")
    [(code, _, err)] = execute([str(world.LAUNCHER)], machine, root, [Call(["index"])])
    assert code == 0, err
    (machine.store / ".curation-log").unlink(missing_ok=True)
    return machine


@pytest.fixture(autouse=True)
def masked_log(monkeypatch):
    """The log of a rename holds the real time and a random group, and each undo marker names the hash of such a
    line: mask them, so the two runs compare by what they logged."""
    content = world._content

    def masked(path, relative):
        data = content(path, relative)
        if path.name != ".curation-log" or not isinstance(data, bytes):
            return data
        return MASKED_VALUES.sub(lambda m: m.group(0).split(b":")[0] + b': "*"', data)

    monkeypatch.setattr(world, "_content", masked)


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("restore-group-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def rename(note: str, stem: str) -> Call:
    return Call(["rename", note, stem])


def restore(handle: str) -> Call:
    return Call(["restore", handle])


def outcomes(rig, calls, setup=None):
    lone, machine, tmp_path = rig
    return compare(lone, machine, tmp_path, calls, setup)


def log_text(tmp_path: Path) -> str:
    return (store_of(tmp_path / "m") / ".curation-log").read_text("utf-8")


# --- the undo of a rename -----------------------------------------------------------------------------------------


def test_a_rename_is_undone_with_its_listings_links_and_sources(lone, machine, tmp_path):
    calls = [rename("retry-with-a-token", "retry-with-a-nonce"), restore("retry-with-a-nonce")]
    [(_, _, _), (code, out, err)] = outcomes((lone, machine, tmp_path), calls)
    assert code == 0 and not err
    assert re.fullmatch(
        r"retry-with-a-nonce\trestored to before rename of \d{4}-\d\d-\d\d \(\d+ files\)\n", out
    ), out
    work = store_of(tmp_path / "m")
    assert (work / TOKEN).is_file() and not (
        work / "knowledge/cache/retry-with-a-nonce.md"
    ).exists()
    assert (work / ".sources/retry-with-a-token/paper.txt").is_file()
    assert "retry-with-a-token.md" in (work / QUEUES).read_text("utf-8")


def test_a_rename_with_no_sources_folder_is_undone(lone, machine, tmp_path):
    calls = [rename("lonely-note", "alone-note"), restore("alone-note")]
    [_, (code, out, _)] = outcomes((lone, machine, tmp_path), calls)
    assert code == 0 and out.startswith("alone-note\trestored to before rename of ")


def test_a_second_restore_walks_back_to_the_entries_before_the_group(lone, machine, tmp_path):
    calls = [
        rename("lonely-note", "alone-note"),
        restore("alone-note"),
        restore("lonely-note"),
    ]
    [_, (first, _, _), (second, _, err)] = outcomes((lone, machine, tmp_path), calls)
    assert first == 0 and second == 2 and "nothing to restore" in err


def test_a_file_changed_since_the_action_refuses_every_undo(lone, machine, tmp_path):
    # the first rename rewrote the queue note; the second one moved it away, so it is no longer as the first left it
    calls = [
        rename("retry-with-a-token", "retry-with-a-nonce"),
        rename("queues-need-limits", "queues-need-bounds"),
        restore("retry-with-a-nonce"),
    ]
    [_, _, (code, out, err)] = outcomes((lone, machine, tmp_path), calls)
    assert (code, out) == (2, "")
    assert err.startswith("mem: knowledge/queue/queues-need-limits.md changed since rename")
    assert err.endswith("so nothing was restored: restore or edit those files by hand\n")
    assert log_text(tmp_path).count('"action": "restore"') == 0


# --- a hand-written group -----------------------------------------------------------------------------------------


def sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def line(handle: str, before: str, after: str, group: str | int = "g1", **extra: object) -> str:
    fields = {
        "t": "2026-12-01T10:00:00Z",
        "action": "unify",
        "handle": handle,
        "group": group,
        "before": before,
        "after": after,
    }
    return json.dumps({**fields, **extra}, ensure_ascii=False) + "\n"


def stored_log(*lines: str, folder: str = "") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (store_of(work) / folder / ".curation-log").write_text(
            "".join(lines), encoding="utf-8", newline=""
        )

    return setup


def test_a_synthesis_left_by_a_group_gets_every_member_back(lone, machine, tmp_path):
    note = STORE_FILES[TOKEN]
    setup = stored_log(
        line("syntheses/topic-one.md", OLD_SYNTHESIS, sha(SYNTHESIS)),
        line(TOKEN, "old note\n", sha(note)),
        line(TOKEN, "older note\n", sha(note), group="g0"),
    )
    [(code, out, err)] = outcomes((lone, machine, tmp_path), [restore("s:topic-one")], setup)
    assert (code, err) == (0, "")
    assert out == "s:topic-one\trestored to before unify of 2026-12-01 (2 files)\n"


def test_a_synthesis_edited_after_the_group_restores_its_own_entry(lone, machine, tmp_path):
    own = json.dumps({
        "t": "2026-12-01T10:00:00Z",
        "action": "edit",
        "handle": "topic-one",
        "before": "own\n",
    })
    setup_group = stored_log(line("syntheses/topic-one.md", OLD_SYNTHESIS, sha("other text\n")))
    setup_own = stored_log(own + "\n", folder="syntheses")

    def setup(work: Path) -> None:
        setup_group(work)
        setup_own(work)

    [(code, out, _)] = outcomes((lone, machine, tmp_path), [restore("s:topic-one")], setup)
    assert code == 0 and out == "s:topic-one\trestored to before edit of 2026-12-01\n"


def test_a_note_in_a_group_whose_file_changed_is_refused_naming_it(lone, machine, tmp_path):
    setup = stored_log(line(TOKEN, "old\n", "0" * 64), line(QUEUES, "old\n", "0" * 64))
    [(code, out, err)] = outcomes((lone, machine, tmp_path), [restore("retry-with-a-token")], setup)
    assert (code, out) == (2, "")
    assert err.startswith(f"mem: {TOKEN}, {QUEUES} changed since unify, so nothing")


def listing_group(work: Path, readme_after: str | None) -> str:
    """A group of the note and the listing of its folder; `readme_after` is the digest the action logged for the
    listing (None: the digest of the listing as it is)."""
    listing = (store_of(work) / README).read_bytes().decode("utf-8")
    note = STORE_FILES[TOKEN]
    return line(TOKEN, "old note\n", sha(note)) + line(
        README, "stale listing\n", readme_after or sha(listing)
    )


def with_listing(readme_after: str | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (store_of(work) / ".curation-log").write_text(
            listing_group(work, readme_after), encoding="utf-8", newline=""
        )

    return setup


def test_a_listing_as_the_action_left_it_gets_its_previous_bytes_back(lone, machine, tmp_path):
    rig = (lone, machine, tmp_path)
    [(code, out, err)] = outcomes(rig, [restore("retry-with-a-token")], with_listing(None))
    assert (code, err) == (0, "")
    assert out.endswith("(2 files)\n")
    assert (store_of(tmp_path / "m") / README).read_text("utf-8") == "stale listing\n"


def test_a_listing_that_changed_since_is_left_alone_and_rebuilt(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        with_listing("0" * 64)(work)
        # a note the listing does not name yet: only a rebuild adds it
        (store_of(work) / "knowledge/cache/new-note.md").write_text(
            knowledge("A new note"), encoding="utf-8", newline="\n"
        )

    [(code, out, err)] = outcomes((lone, machine, tmp_path), [restore("retry-with-a-token")], setup)
    assert (code, err) == (0, "")
    assert out.endswith("(1 files)\n")
    listing = (store_of(tmp_path / "m") / README).read_text("utf-8")
    assert "new-note" in listing and "stale listing" not in listing


def test_a_member_marked_undone_is_not_undone_again(lone, machine, tmp_path):
    note = STORE_FILES[TOKEN]
    first = line(TOKEN, "old\n", sha(note))
    second = line(
        "knowledge/cache/lru-evicts.md",
        "older\n",
        sha(STORE_FILES["knowledge/cache/lru-evicts.md"]),
    )
    key = hashlib.sha256(second.rstrip("\n").encode("utf-8")).hexdigest()[:16]
    marker = json.dumps({
        "t": "2026-12-01T11:00:00Z",
        "action": "restore",
        "handle": "x",
        "undone": key,
    })
    setup = stored_log(first, second, marker + "\n")
    [(code, out, _)] = outcomes((lone, machine, tmp_path), [restore("retry-with-a-token")], setup)
    assert code == 0 and out.endswith("(1 files)\n")


def stray_marker_listing(work: Path) -> None:
    (store_of(work) / "knowledge" / "README.md").write_text(
        "<!-- hub:index:start -->\n", encoding="utf-8", newline="\n"
    )


def test_an_index_python_refuses_after_the_undo_is_worded_as_python_words_it(
    lone, machine, tmp_path
):
    """The members are put back, then the rebuild is refused: Python's message, the files already restored."""
    log = stored_log(line(TOKEN, "old\n", sha(STORE_FILES[TOKEN])))

    def setup(work: Path) -> None:
        log(work)
        stray_marker_listing(work)

    [(code, out, err)] = outcomes((lone, machine, tmp_path), [restore("retry-with-a-token")], setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: knowledge/README.md: index markers must be exactly one")


def renamed_paper_group(work: Path) -> None:
    """A renamed paper whose new file has a year the index cannot judge; the undo removes it and puts back a fine text."""
    (store_of(work) / PAPER).parent.mkdir(parents=True, exist_ok=True)
    (store_of(work) / PAPER).write_text(paper(HUGE_YEAR), encoding="utf-8", newline="\n")
    entry = line(
        PAPER,
        paper("2020"),
        sha(paper(HUGE_YEAR)),
        action="rename",
        **{"from": "literature/cache/old-paper.md"},
    )
    (store_of(work) / ".curation-log").write_text(entry, encoding="utf-8", newline="")


def test_a_renamed_member_is_judged_without_the_file_the_undo_removes(lone, machine, tmp_path):
    [(code, out, err)] = outcomes(
        (lone, machine, tmp_path), [restore("a-paper")], renamed_paper_group
    )
    assert code == 0 and not err, err
    assert out.startswith("a-paper\trestored to before rename of "), out
    work = store_of(tmp_path / "m")
    assert not (work / PAPER).exists() and (work / "literature/cache/old-paper.md").is_file()


# --- what goes to Python ------------------------------------------------------------------------------------------


PAPER = "literature/cache/a-paper.md"
HUGE_YEAR = "1" + "0" * 39


def paper(year: str) -> str:
    return f"---\ntitle: A paper\nyear: {year}\ntopics: [cache]\nkind: paper\nlevel: basic\n---\n\nText.\n"


def paper_group(work: Path) -> None:
    """The paper as the action left it is fine; the text the undo puts back has a year the index cannot judge."""
    (store_of(work) / PAPER).parent.mkdir(parents=True, exist_ok=True)
    (store_of(work) / PAPER).write_text(paper("2020"), encoding="utf-8", newline="\n")
    entry = line(PAPER, paper(HUGE_YEAR), sha(paper("2020")))
    (store_of(work) / ".curation-log").write_text(entry, encoding="utf-8", newline="")


PAPER_CASE = "member-whose-restored-text-the-index-cannot-judge"
# (setup, what the refusal says)
REFUSED = {
    PAPER_CASE: (paper_group, "the index cannot be rebuilt"),
    "group-of-another-kind": (
        stored_log(line(TOKEN, "old\n", sha(STORE_FILES[TOKEN]), group=7)),
        "names no group to restore",
    ),
    "member-outside-the-store": (
        stored_log(
            line(TOKEN, "old\n", sha(STORE_FILES[TOKEN])),
            line("../outside.md", "old\n", "0" * 64),
        ),
        "../outside.md, which is not a file of the store",
    ),
    "member-with-an-origin-that-is-no-text": (
        stored_log(line(TOKEN, "old\n", sha(STORE_FILES[TOKEN]), **{"from": 3})),
        "origin is not text",
    ),
}

DEFERRED = {}


def test_a_log_line_only_pythons_json_reads_is_skipped(lone, machine, tmp_path):
    setup = stored_log('{"before": NaN}\n', line(TOKEN, "old\n", sha(STORE_FILES[TOKEN])))
    [(code, _, err)] = outcomes((lone, machine, tmp_path), [restore("retry-with-a-token")], setup)
    assert (code, err) == (0, "")


@pytest.mark.parametrize("case", list(REFUSED))
def test_a_group_the_restore_cannot_undo_is_refused_before_any_write(case, lone, machine, tmp_path):
    setup, said = REFUSED[case]
    call = restore("a-paper" if case == PAPER_CASE else "retry-with-a-token")
    answered(lone, machine, tmp_path, call, setup, 2, said)


@pytest.mark.parametrize("case", list(DEFERRED))
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, lone, machine, tmp_path):
    args = [restore("retry-with-a-token")]
    work = reset(machine, tmp_path / "lone")
    DEFERRED[case](work)
    before = snapshot(work)
    locks = sorted(work.rglob("memory-write.lock"))
    [(code, _, err)] = execute(lone, machine, work, args)
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert sorted(work.rglob("memory-write.lock")) == locks, "the binary took the lock to defer"
    assert "mem-py" in err and code != 0
