"""Differential test of the native `mem synthesis split --status` and `--candidate` against the Python launcher (Task 12j
of the Rust port plan).

Same method as `test_synthesis_add_cli.py`: one machine (a project, a store with a topic tree, a synthesis whose part
has seven notes on a descendant topic, a data folder) is built once; each case resets a copy, runs the command through
`mem-py`, resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder under the
machine are compared. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral
cases show that the binary writes nothing and hands the call over. Every refusal of Python's
for these modes is the binary's own; argparse's usage errors and help may be handed over; `--preview`, `--apply`,
`--undo` and `--status` over real splits are in `test_synthesis_split_apply_cli.py`.
"""

from __future__ import annotations

import base64
import hashlib
import json
from pathlib import PurePosixPath
from typing import TYPE_CHECKING

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    LAUNCHER,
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
QUEUES = (
    "---\ntitle: Queues\ntopics: [cache]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    '## Basics\n\nQueues order work.\nÑandú "quoted" \\ back\ttab\n\nSources: experience 2026-11-30\n\n'
    "## Last\n\nFinal words.\n\nSources: https://example.org/queues\n"
)
SHARDS = (
    "---\ntitle: Shards\ntopics: [shard]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nOnly the summary.\n"
)
RECEIPT = {
    "version": 1,
    "group": "0" * 32,
    "state": "applied",
    "entries": [{"path": "syntheses/queues.md", "original": None, "after": None, "digest": None}],
}


def note(part: str, topics: str) -> str:
    return (
        f"---\nclaim: A claim\ntopics: [{topics}]\npart_of: {part}\nconfidence: high\nlevel: basic\n"
        "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nA claim.\n"
    )


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text(TOPICS, encoding="utf-8", newline="\n")
    files = {
        "syntheses/queues.md": QUEUES,
        "knowledge/z-dir/last.md": note("queues#basics", "queue"),
        "knowledge/queue-x/m.md": note("queues#basics", "queue"),
        "knowledge/cache/other.md": note("queues#last", "queue"),
        "literature/queue/paper.md": "---\ntitle: A paper\ntopics: [queue]\npart_of: queues#basics\n---\n\nx\n",
        **{f"knowledge/queue/n{n}.md": note("queues#basics", "queue, shard") for n in range(5)},
    }
    for rel, text in files.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-split-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def candidate(part: str = "s:queues#basics", topic: str = "queue") -> list[str]:
    return ["synthesis", "split", "--candidate", part, topic]


STATUS = ["synthesis", "split", "--status"]


def store_file(rel: str, text: str = "x") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def together(*setups: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            each(work)

    return setup


def run_one(lone, machine, tmp_path, args, **options):
    setup = options.pop("setup", None)
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(args, **options)], setup)
    return code, out, err


# --- what is printed -----------------------------------------------------------------------------------------------


def test_a_candidate_names_its_notes_conflicts_and_the_digest_of_each_file(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, candidate())
    assert (code, err) == (0, "")
    data = json.loads(out)
    assert data["destination"] == "queue"
    assert data["conflicts"] == ["shard"]
    assert len(data["moves"]) == 7
    expected = data["proposal"]["expected"]
    assert expected["syntheses/queue.md"] is None
    assert list(expected) == sorted(expected, key=lambda rel: PurePosixPath(rel).parts)
    assert list(expected).index("knowledge/queue/n4.md") < list(expected).index(
        "knowledge/queue-x/m.md"
    )


def test_a_destination_that_exists_is_named_by_its_handle(lone, machine, tmp_path):
    setup = store_file("syntheses/shards.md", SHARDS)
    code, out, err = run_one(lone, machine, tmp_path, candidate(topic="shard"), setup=setup)
    assert (code, err) == (0, "")
    assert json.loads(out)["destination"] == "shards"


def test_the_prefix_of_the_reference_may_be_left_out(lone, machine, tmp_path):
    code, _, err = run_one(lone, machine, tmp_path, candidate("queues#basics"))
    assert code == 0, err


def test_a_store_given_by_the_root_option_answers_too(lone, machine, tmp_path):
    root = str(machine.store).replace(str(machine.root), str(tmp_path / "m"))
    code, _, err = run_one(lone, machine, tmp_path, ["--root", root, *candidate()])
    assert code == 0, err


@pytest.mark.parametrize(
    "setup",
    [
        None,
        together(store_file(".split-recovery/run.lock", "")),
        together(store_file(".split-recovery/run.lock", ""), store_file(".split-history/x.txt")),
        together(store_file(".split-recovery/run.lock", ""), store_file(".split-history/.keep")),
        together(
            store_file(".split-recovery/run.lock", ""), store_file(".split-recovery/journal.json")
        ),
        together(store_file(".split-recovery/other", "")),
        store_file(".split-history/a.json.txt"),
    ],
    ids=[
        "never-used",
        "lock-and-no-history",
        "history-without-receipts",
        "history-with-a-hidden-file",
        "journal-pending",
        "folder-without-lock",
        "history-without-lock",
    ],
)
def test_the_status_of_a_store_with_no_receipt(setup, lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, STATUS, setup=setup)
    assert (code, err) == (0, "")
    assert json.loads(out)["groups"] == []


def a_receipt(work: Path) -> None:
    store_file(".split-recovery/run.lock", "")(work)
    store_file(".split-history/" + "0" * 32 + ".json", json.dumps(RECEIPT))(work)


def test_the_status_lists_the_group_of_an_applied_receipt(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, STATUS, setup=a_receipt)
    assert (code, err) == (0, "")
    assert json.loads(out) == {"pending": False, "groups": ["0" * 32]}


def crlf(text: str) -> str:
    return text.replace("\n", "\r\n")


@pytest.mark.parametrize(
    "setup",
    [
        store_file("knowledge/queue/n0.md", "\ufeff" + note("queues#basics", "queue, shard")),
        store_file("knowledge/queue/n1.md", crlf(note("queues#basics", "queue, shard"))),
        store_file(
            "knowledge/queue/n2.md",
            note("queues#basics", "queue, shard").replace(
                "A claim\ntopics", "Ñandú ñ 日本\ntopics", 1
            ),
        ),
        store_file(
            "literature/queue/paper.md",
            "---\ntitle: Ñandú, la 日本 paper\ntopics: [queue]\npart_of: queues#basics\n---\n\nx\n",
        ),
        store_file(
            "knowledge/queue/n3.md",
            note("queues#basics", "queue, shard").replace(
                "level: basic", "level: basic\nsuperseded_by: n4"
            ),
        ),
    ],
    ids=[
        "bom-note",
        "crlf-note",
        "non-ascii-claim",
        "non-ascii-title",
        "superseded-member",
    ],
)
def test_a_candidate_matches_python_on_encodings_and_superseded_members(
    setup, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, candidate(), setup=setup)
    assert (code, err) == (0, "")
    assert json.loads(out)["destination"] == "queue"


# --- what Python answers -------------------------------------------------------------------------------------------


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
    assert handed_over(args, code, err)


def a_shared_destination(work: Path) -> None:
    store_file("syntheses/shards.md", SHARDS)(work)
    store_file("syntheses/also-shard.md", SHARDS)(work)


LONE_CR_NOTE = '---\rpart_of: "s:queues#basics"\r---\nbody one'

DEFERRED = {
    "a-lone-cr-in-a-member": (candidate(), store_file("literature/x/a.md", LONE_CR_NOTE)),
    "a-lone-cr-in-a-bystander": (
        candidate(),
        store_file("knowledge/cache/other.md", note("queues#last", "queue").replace("\n", "\r")),
    ),
    "two-choices": (["synthesis", "split", "--status", "--recover"], None),
    "help": (["synthesis", "split", "--help"], None),
    "joined-value": (["synthesis", "split", "--candidate=s:queues#basics", "queue"], None),
    "a-missing-topic": (["synthesis", "split", "--candidate", "s:queues#basics"], None),
}


@pytest.mark.parametrize(
    ("args", "said"),
    [
        (["synthesis", "split"], "one of --candidate"),
        (candidate(topic="-queue"), "-queue"),
    ],
    ids=["no-choice", "a-value-that-starts-with-a-dash"],
)
def test_a_split_line_that_cannot_be_run_is_a_usage_error(args, said, lone, machine, tmp_path):
    answered(lone, machine, tmp_path, Call(args), None, 2, said)


# What Python refuses and the binary words itself: same code, output and files as Python, an error line.
REFUSED_NATIVELY = {
    "a-section-named-twice": (
        candidate(),
        store_file("syntheses/queues.md", QUEUES + "\n## Basics!\n\nAgain.\n"),
    ),
    "the-part-is-a-broken-synthesis": (
        candidate("s:broken#x"),
        store_file("syntheses/broken.md", "no frontmatter\n"),
    ),
    "an-unknown-topic-with-spaces": (candidate(topic="Loose Topic"), None),
    "a-proposal-that-is-a-folder": (["synthesis", "split", "--preview", "home"], None),
    "a-proposal-that-is-not-utf8": (
        ["synthesis", "split", "--apply", "p.json"],
        lambda work: (work / "home" / "proj" / "p.json").write_bytes(b'{"a": "\xff"}'),
    ),
    "no-such-part": (candidate("s:queues#nothing"), None),
    "no-such-synthesis": (candidate("s:nothing#basics"), None),
    "no-section": (candidate("s:queues"), None),
    "empty-section": (candidate("s:queues#"), None),
    "the-summary": (candidate("s:queues#summary"), None),
    "no-such-topic": (candidate(topic="vault"), None),
    "too-few-notes": (candidate("s:queues#last"), None),
    "an-occupied-destination": (candidate(), store_file("syntheses/queue.md", SHARDS)),
    "two-destinations": (candidate(topic="shard"), a_shared_destination),
    "a-reference-that-is-no-handle": (candidate("s:Queues#basics"), None),
    "preview-of-a-file-that-is-not-there": (["synthesis", "split", "--preview", "p.json"], None),
    "apply": (["synthesis", "split", "--apply", "p.json"], None),
    "apply-with-a-group": (["synthesis", "split", "--apply", "p.json", "--group", "0" * 32], None),
    "a-store-that-is-not-there": (["--root", "NOWHERE", *STATUS], None),
}


@pytest.mark.parametrize("case", REFUSED_NATIVELY, ids=str)
def test_a_refusal_of_python_is_answered_as_python_answers_it(case, lone, machine, tmp_path):
    args, setup = REFUSED_NATIVELY[case]
    code, out, err = run_one(lone, machine, tmp_path, args, setup=setup)
    assert (code, out) == (2, "") and err.startswith("mem: "), (code, out, err)


def test_a_broken_synthesis_of_another_topic_is_named_and_left_out(lone, machine, tmp_path):
    setup = store_file("syntheses/broken.md", QUEUES.replace("## Summary", "## Intro"))
    _, err = answered(lone, machine, tmp_path, Call(candidate()), setup, 0, '"proposal"')
    assert "syntheses/broken.md" in err and "left out" in err, err


@pytest.mark.parametrize(
    "broken",
    [SHARDS.replace("[shard]", "[queue]").replace("## Summary", "## Intro"), "no frontmatter\n"],
    ids=["declares-the-topic", "topics-unreadable"],
)
def test_a_broken_synthesis_that_may_be_the_destination_refuses_the_split(
    broken, lone, machine, tmp_path
):
    setup = store_file("syntheses/broken.md", broken)
    answered(lone, machine, tmp_path, Call(candidate()), setup, 2, "syntheses/broken.md")


def test_an_abbreviated_status_answers_as_the_whole_option_does(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, ["synthesis", "split", "--stat"])
    assert (code, err) == (0, "")
    assert (code, out, err) == run_one(lone, machine, tmp_path, STATUS)


def test_a_synthesis_with_crlf_line_ends_is_split_as_python_splits_it(lone, machine, tmp_path):
    setup = store_file("syntheses/queues.md", crlf(QUEUES))
    _, _, err = run_one(lone, machine, tmp_path, candidate(), setup=setup)
    assert "hand-over" not in err


ANSWERED = {
    "a-lone-cr-in-a-bystander": (2, "knowledge/cache/other.md has a carriage return"),
    "a-lone-cr-in-a-member": (2, "literature/x/a.md has a carriage return"),
}


@pytest.mark.parametrize("case", DEFERRED, ids=str)
def test_what_the_binary_leaves_to_python_is_left_before_any_write(
    case, lone, beside, machine, tmp_path
):
    args, setup = DEFERRED[case]
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[case])
        return
    defers((lone, beside, machine, tmp_path), args, setup=setup)


def test_a_sandboxed_session_is_answered_as_python_answers(lone, machine, tmp_path):
    run_one(lone, machine, tmp_path, STATUS, env={"MEM_SANDBOX": "1"})


def test_a_held_run_lock_refuses_the_status_without_a_write(lone, machine, tmp_path):
    fcntl = pytest.importorskip("fcntl")

    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "held")
        store_file(".split-recovery/run.lock", "")(work)
        before = snapshot(work)
        with (store_of(work) / ".split-recovery" / "run.lock").open("rb") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            results = execute(command, machine, work, [Call(STATUS)])
        assert snapshot(work) == before, "the status wrote under a held lock"
        outcomes.append((results, snapshot(work)))
    python, rust = outcomes
    assert rust == python
    assert rust[0] == [(2, "", "mem: another file operation or recovery is running\n")]


# --- --recover -----------------------------------------------------------------------------------------------------

RECOVER = ["synthesis", "split", "--recover"]
JOURNAL = ".split-recovery/journal.json"
ROLLED_BACK = "knowledge/queue/n1.md"


def pending_journal(
    text: str | None = None, *, current: str = "changed\n"
) -> Callable[[Path], None]:
    """A version 2 journal that puts `ROLLED_BACK` back to its stored text; `current` is what the file holds now."""

    def setup(work: Path) -> None:
        path = store_of(work) / ROLLED_BACK
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("stored\n", encoding="utf-8", newline="\n")
        entry = {
            "path": ROLLED_BACK,
            "original": base64.b64encode(b"stored\n").decode(),
            "after": hashlib.sha256(b"changed\n").hexdigest(),
        }
        path.write_text(current, encoding="utf-8", newline="\n")
        body = text if text is not None else json.dumps({"version": 2, "entries": [entry]})
        store_file(JOURNAL, body)(work)

    return setup


def test_recover_with_nothing_pending_leaves_only_the_lock_file(lone, machine, tmp_path):
    code, out, err = run_one(lone, machine, tmp_path, RECOVER)
    assert (code, out, err) == (0, "nothing to recover\n", "")


def test_recover_puts_the_files_back_and_clears_the_journal(lone, machine, tmp_path):
    [(code, out, err)] = compare(lone, machine, tmp_path, [Call(RECOVER)], pending_journal())
    assert (code, out, err) == (0, "recovered\n", "")


@pytest.mark.parametrize(
    "journal",
    [
        "{}",
        "[]",
        '{"version": 1, "entries": []}',
        '{"version": 2, "entries": [1]}',
        '{"version": 2, "entries": [{"path": "knowledge/queue/n1.md", "after": null}]}',
    ],
)
def test_recover_refuses_a_journal_of_another_shape_as_python_does(
    journal, lone, machine, tmp_path
):
    code, out, err = run_one(lone, machine, tmp_path, RECOVER, setup=pending_journal(journal))
    assert (code, out) == (2, "") and err.startswith("mem: "), (code, out, err)


def test_recover_refuses_a_file_changed_since_the_journal(lone, machine, tmp_path):
    code, out, err = run_one(
        lone, machine, tmp_path, RECOVER, setup=pending_journal(current="someone else\n")
    )
    assert (code, out) == (2, "") and "refused changed files" in err, (code, out, err)


def test_recover_with_a_busy_lock_changes_nothing(lone, machine, tmp_path):
    locks = pytest.importorskip("memory_cli.core.platform.locks")
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "busy")
        pending_journal()(work)
        folder = store_of(work) / ".split-recovery"
        fd = locks.open_lock(folder / "run.lock")
        locks.try_lock(fd)
        try:
            results = execute(command, machine, work, [Call(RECOVER)])
        finally:
            locks.release(fd)
        outcomes.append((results, snapshot(work)))
    python, rust = outcomes
    assert rust == python
    assert rust[0] == [(2, "", "mem: another file operation or recovery is running\n")]


def test_a_journal_that_is_not_json_is_refused_before_any_write(lone, machine, tmp_path):
    said = "journal.json is not a readable recovery journal"
    answered(lone, machine, tmp_path, Call(RECOVER), pending_journal("not json"), 2, said)
