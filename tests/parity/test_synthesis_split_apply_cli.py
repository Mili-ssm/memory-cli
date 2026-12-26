"""Differential test of the native `mem synthesis split --preview FILE` and `--apply FILE [--group ID]` against the
Python launcher (Task 12j2 of the Rust port plan).

Same method as `test_synthesis_split_cli.py`: one machine (a store with a topic tree, a synthesis whose part has six
notes on one topic, a proposal file) is built once; each case resets a copy, runs the command through `mem-py`,
resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder under the machine are
compared. A call without `--group` leaves the group to chance: the group is masked in the output, the receipt's
name and its text. The native cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases
show that the binary writes nothing and hands the call over.
"""

from __future__ import annotations

import hashlib
import json
import re
from typing import TYPE_CHECKING, Any

import pytest
from parity.usage_parity import handed_over
from parity.write_cli_answers import answered
from parity.write_cli_world import (
    LAUNCHER,
    Call,
    Machine,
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

GROUP = "ab" * 16
TOPICS = "cache: {}\nqueue: {parent: cache}\nshard: {parent: queue}\nvault: {}\n"
NOTES = [f"n{n}" for n in range(6)]
LINKS = [f"[{name}](../knowledge/queue/{name}.md)" for name in NOTES]
QUEUES = (
    "---\ntitle: Queues\ntopics: [cache]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nWhat it says.\n\n"
    f"## Basics\n\nQueues order work. Workers take jobs in turn {LINKS[0]}. Retries use 3 attempts "
    f"{LINKS[1]}. Shards split keys across 4 nodes {LINKS[2]}.\n\nSources: {', '.join(LINKS)}\n\n"
    "## Last\n\nFinal words.\n\nSources: https://example.org/queues\n"
)
SHARDS = (
    "---\ntitle: Shards\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
    "## Summary\n\nOnly the summary.\n"
)
PARENT = "Queues order work.\n\nSources: experience 2026-11-30"
CHILD = (
    f"Workers take jobs in turn {LINKS[0]}. Retries use 3 attempts {LINKS[1]}. Shards split keys "
    f"across 4 nodes {LINKS[2]}.\n\nSources: {', '.join(LINKS)}"
)
PROPOSAL = "p.json"
SPLIT = ["synthesis", "split"]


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
        **{f"knowledge/queue/{name}.md": note("queues#basics", "queue") for name in NOTES},
        "knowledge/cache/other.md": note("queues#last", "queue"),
    }
    for rel, text in files.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("synthesis-split-apply-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def store_file(rel: str, text: str = "x") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def together(*setups: Callable[[Path], None] | None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for each in setups:
            if each is not None:
                each(work)

    return setup


def proposal_file(
    machine: Machine,
    fields: dict[str, str] | None = None,
    *,
    after: Callable[[Path], None] | None = None,
) -> Callable[[Path], None]:
    """Writes `p.json` from what Python's `--candidate` says about the store as it is, with the given fields."""

    def setup(work: Path) -> None:
        [(code, out, err)] = execute(
            [str(LAUNCHER)],
            machine,
            work,
            [Call([*SPLIT, "--candidate", "s:queues#basics", "queue"])],
        )
        assert code == 0, err
        data = json.loads(out)["proposal"]
        data |= {"parent_text": PARENT, "child_heading": "Queue internals", "child_text": CHILD}
        data |= fields or {}
        (work / "home" / "proj" / PROPOSAL).write_text(
            json.dumps(data), encoding="utf-8", newline="\n"
        )
        if after is not None:
            after(work)

    return setup


def raw_proposal(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (work / "home" / "proj" / PROPOSAL).write_text(text, encoding="utf-8", newline="\n")

    return setup


def preview() -> list[str]:
    return [*SPLIT, "--preview", PROPOSAL]


def apply(*extra: str) -> list[str]:
    return [*SPLIT, "--apply", PROPOSAL, *extra]


def masked(snap: dict[str, Any], group: str | None) -> dict[str, Any]:
    if group is None:
        return snap
    return {
        name.replace(group, "G"): data.replace(group.encode(), b"G")
        if isinstance(data, bytes)
        else data
        for name, data in snap.items()
    }


def run_both(  # ruff: ignore[too-many-arguments]
    lone, machine, tmp_path, args, setup, *, random_group=False, journal_left=False, env=None
):
    """Python, then the lone binary, on fresh copies; the two must leave the same machine and say the same."""
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        [(code, out, err)] = execute(command, machine, work, [Call(args, env=env or {})])
        group = out.strip() if random_group and code == 0 else None
        if group is not None:
            assert re.fullmatch(r"[0-9a-f]{32}", group), out
            out = "G\n"
        outcomes.append(((code, out, err), masked(snapshot(work), group), work))
    (py_run, py_files, _), (rs_run, rs_files, work) = outcomes
    assert rs_run == py_run
    assert rs_files == py_files
    assert journal_left or not (store_of(work) / ".split-recovery" / "journal.json").exists()
    return rs_run, work


# --- what is printed and written -----------------------------------------------------------------------------------


def test_a_preview_shows_the_two_parts_the_destination_and_the_moved_notes(lone, machine, tmp_path):
    (code, out, err), _ = run_both(lone, machine, tmp_path, preview(), proposal_file(machine))
    assert (code, err) == (0, "")
    data = json.loads(out)
    assert data["destination"] == "queue#queue-internals"
    assert data["conflicts"] == []
    assert len(data["moves"]) == 6
    assert data["moved"].rstrip().endswith("(../knowledge/queue/n5.md)")
    assert "See also: [Queue internals](queue.md#queue-internals)" in data["retained"]


def test_a_preview_writes_nothing(lone, machine, tmp_path):
    _, work = run_both(lone, machine, tmp_path, preview(), proposal_file(machine))
    assert not (store_of(work) / "syntheses" / "queue.md").exists()
    assert not (store_of(work) / ".split-recovery").exists()


def test_an_apply_writes_the_files_and_a_receipt_under_a_random_group(lone, machine, tmp_path):
    (code, out, err), work = run_both(
        lone, machine, tmp_path, apply(), proposal_file(machine), random_group=True
    )
    assert (code, out, err) == (0, "G\n", "")
    store = store_of(work)
    assert (store / "syntheses" / "queue.md").is_file()
    assert 'part_of: "queue#queue-internals"' in (store / "knowledge/queue/n0.md").read_text(
        "utf-8"
    )
    [receipt] = (store / ".split-history").glob("*.json")
    assert json.loads(receipt.read_text("utf-8"))["state"] == "applied"


def test_an_apply_with_a_group_names_the_receipt_after_it(lone, machine, tmp_path):
    (code, out, err), work = run_both(
        lone, machine, tmp_path, apply("--group", GROUP), proposal_file(machine)
    )
    assert (code, out, err) == (0, GROUP + "\n", "")
    assert (store_of(work) / ".split-history" / f"{GROUP}.json").is_file()


def test_the_group_may_come_before_the_file(lone, machine, tmp_path):
    args = [*SPLIT, "--group", GROUP, "--apply", PROPOSAL]
    (code, out, _), _ = run_both(lone, machine, tmp_path, args, proposal_file(machine))
    assert (code, out) == (0, GROUP + "\n")


def test_an_apply_in_the_joined_form_writes_under_a_random_group(lone, machine, tmp_path):
    args = [*SPLIT, f"--apply={PROPOSAL}"]
    (code, out, err), work = run_both(
        lone, machine, tmp_path, args, proposal_file(machine), random_group=True
    )
    assert (code, out, err) == (0, "G\n", "")
    assert (store_of(work) / "syntheses" / "queue.md").is_file()


def test_an_abbreviated_preview_shows_what_the_whole_option_shows(lone, machine, tmp_path):
    args = [*SPLIT, "--prev", PROPOSAL]
    (code, out, err), _ = run_both(lone, machine, tmp_path, args, proposal_file(machine))
    assert (code, err) == (0, "")
    assert json.loads(out)["destination"] == "queue#queue-internals"


def test_a_destination_that_exists_receives_the_section(lone, machine, tmp_path):
    setup = together(store_file("syntheses/shards.md", SHARDS), proposal_file(machine))
    (code, out, err), work = run_both(lone, machine, tmp_path, apply("--group", GROUP), setup)
    assert (code, out, err) == (0, GROUP + "\n", "")
    text = (store_of(work) / "syntheses" / "shards.md").read_text("utf-8")
    assert "## Queue internals" in text
    assert "updated: '2026-12-06'" in text


@pytest.mark.parametrize(
    "heading",
    ["日本語", "😀", "\uff31\uff35\uff25\uff35\uff25", "QUEUE"],
    ids=["han-only", "emoji-only", "full-width", "case-only"],
)
@pytest.mark.parametrize("which", [apply, preview])
def test_a_child_heading_that_is_empty_or_taken_by_unicode_rules_is_refused_as_python_refuses_it(
    heading, which, lone, machine, tmp_path
):
    setup = together(
        store_file("syntheses/shards.md", SHARDS + "\n## Queue\n\ntext\n"),
        proposal_file(machine, {"child_heading": heading}),
    )
    run_both(lone, machine, tmp_path, which("--group", GROUP) if which is apply else which(), setup)


def test_a_store_given_by_the_root_option_answers_too(lone, machine, tmp_path):
    work_store = str(machine.store).replace(str(machine.root), str(tmp_path / "m"))
    args = ["--root", work_store, *preview()]
    (code, _, err), _ = run_both(lone, machine, tmp_path, args, proposal_file(machine))
    assert code == 0, err


# --- what the binary refuses in Python's words ---------------------------------------------------------------------


def unmarked(machine: Machine) -> Callable[[Path], None]:
    """The proposal, in a store without its `mem-store.yaml`: Python's dispatch calls it read-only."""
    with_proposal = proposal_file(machine)

    def setup(work: Path) -> None:
        with_proposal(work)
        (store_of(work) / "mem-store.yaml").unlink()

    return setup


@pytest.mark.parametrize("args", [apply(), [*SPLIT, "--recover"]], ids=["apply", "recover"])
def test_a_split_that_writes_is_refused_on_a_read_only_store(args, lone, machine, tmp_path):
    (code, out, err), _ = run_both(lone, machine, tmp_path, args, unmarked(machine))
    assert (code, out) == (2, "") and "writes to the store, which is read-only" in err, err


def test_a_preview_still_runs_on_a_read_only_store(lone, machine, tmp_path):
    (code, _, err), _ = run_both(lone, machine, tmp_path, preview(), unmarked(machine))
    assert (code, err) == (0, ""), err


def stale(work: Path) -> None:
    store_file("knowledge/queue/n0.md", note("queues#basics", "queue") + "\nmore\n")(work)


def conflicting(work: Path) -> None:
    for name in NOTES[:5]:
        store_file(f"knowledge/queue/{name}.md", note("queues#basics", "queue, shard"))(work)


REFUSALS = {
    "child-heading-is-the-summary": (apply(), {"child_heading": "Summary"}, "invalid or colliding"),
    "child-heading-has-no-letters": (apply(), {"child_heading": "!!!"}, "invalid or colliding"),
    "child-text-blank": (apply(), {"child_text": "\n \n"}, "both part bodies are required"),
    "parent-text-blank": (preview(), {"parent_text": ""}, "both part bodies are required"),
}
SHAPES = {
    "an-empty-object": "{}",
    "an-array": "[]",
    "a-missing-field": json.dumps({"part": "x"}),
    "a-field-that-is-no-string": json.dumps({
        "part": 1,
        "topic": "t",
        "parent_text": "a",
        "child_heading": "b",
        "child_text": "c",
        "expected": {},
    }),
    "an-expected-digest-that-is-no-string": json.dumps({
        "part": "p",
        "topic": "t",
        "parent_text": "a",
        "child_heading": "b",
        "child_text": "c",
        "expected": {"x": 1},
    }),
    "an-expected-that-is-no-object": json.dumps({
        "part": "p",
        "topic": "t",
        "parent_text": "a",
        "child_heading": "b",
        "child_text": "c",
        "expected": [],
    }),
}


@pytest.mark.parametrize("case", ["child-heading-is-the-summary", "child-heading-has-no-letters"])
@pytest.mark.parametrize("which", [apply, preview])
def test_a_child_section_that_cannot_exist_is_refused(case, which, lone, machine, tmp_path):
    _, fields, why = REFUSALS[case]
    (code, out, err), _ = run_both(lone, machine, tmp_path, which(), proposal_file(machine, fields))
    assert (code, out) == (2, "")
    assert why in err


@pytest.mark.parametrize("case", ["child-text-blank", "parent-text-blank"])
def test_a_part_without_text_is_refused(case, lone, machine, tmp_path):
    args, fields, why = REFUSALS[case]
    (code, out, err), _ = run_both(lone, machine, tmp_path, args, proposal_file(machine, fields))
    assert (code, out) == (2, "")
    assert why in err


@pytest.mark.parametrize("which", [apply, preview])
def test_a_proposal_whose_files_changed_since_it_was_made_is_refused(
    which, lone, machine, tmp_path
):
    (code, _, err), work = run_both(
        lone, machine, tmp_path, which(), proposal_file(machine, after=stale)
    )
    assert (code, err) == (2, "mem: split snapshot changed\n")
    assert not (store_of(work) / ".split-history").exists()


@pytest.mark.parametrize("case", SHAPES, ids=str)
@pytest.mark.parametrize("which", [apply, preview])
def test_a_file_that_is_not_a_proposal_is_refused(case, which, lone, machine, tmp_path):
    (code, out, err), work = run_both(lone, machine, tmp_path, which(), raw_proposal(SHAPES[case]))
    assert (code, out) == (2, "")
    assert err.startswith(("mem: proposal ", "mem: expected "))
    assert not (store_of(work) / ".split-recovery").exists()


def test_a_history_that_is_a_file_is_named_by_the_failed_folder_and_rolled_back(
    lone, machine, tmp_path
):
    setup = together(proposal_file(machine), store_file(".split-history", "not a folder"))
    (code, out, err), work = run_both(lone, machine, tmp_path, apply("--group", GROUP), setup)
    assert (code, out) == (2, "")
    assert err.startswith("mem: ") and ".split-history" in err
    assert not (store_of(work) / "syntheses" / "queue.md").exists()


def test_the_conflicts_of_a_preview_are_listed(lone, machine, tmp_path):
    setup = together(conflicting, proposal_file(machine))
    (code, out, err), _ = run_both(lone, machine, tmp_path, preview(), setup)
    assert (code, err) == (0, "")
    assert json.loads(out)["conflicts"] == ["shard"]


def test_an_apply_with_conflicts_is_refused_and_leaves_only_the_lock(lone, machine, tmp_path):
    setup = together(conflicting, proposal_file(machine))
    (code, out, err), work = run_both(lone, machine, tmp_path, apply(), setup)
    assert (code, out, err) == (2, "", "mem: split has conflicts\n")
    assert not (store_of(work) / ".split-history").exists()
    assert (store_of(work) / ".split-recovery" / "run.lock").is_file()


def test_an_invalid_group_is_refused_before_the_lock(lone, machine, tmp_path):
    (code, out, err), work = run_both(
        lone, machine, tmp_path, apply("--group", "XYZ"), proposal_file(machine)
    )
    assert (code, out, err) == (2, "", "mem: invalid split group\n")
    assert not (store_of(work) / ".split-recovery").exists()


def test_an_empty_group_is_an_invalid_one(lone, machine, tmp_path):
    (code, _, err), _ = run_both(
        lone, machine, tmp_path, apply("--group", ""), proposal_file(machine)
    )
    assert (code, err) == (2, "mem: invalid split group\n")


def test_a_group_used_before_is_refused(lone, machine, tmp_path):
    receipt = store_file(f".split-history/{GROUP}.json", "{}")
    setup = together(proposal_file(machine), receipt)
    (code, out, err), work = run_both(lone, machine, tmp_path, apply("--group", GROUP), setup)
    assert (code, out, err) == (2, "", f"mem: split group already used: {GROUP}\n")
    assert (store_of(work) / ".split-recovery" / "run.lock").is_file()
    assert not (store_of(work) / "syntheses" / "queue.md").exists()


def test_a_pending_recovery_stops_the_apply_after_the_lock(lone, machine, tmp_path):
    pending = store_file(".split-recovery/journal.json", "x")
    setup = together(proposal_file(machine), pending)
    (code, out, err), work = run_both(lone, machine, tmp_path, apply(), setup, journal_left=True)
    assert (code, out, err) == (2, "", "mem: split recovery is pending\n")
    assert not (store_of(work) / ".split-history").exists()


# --- what Python answers -------------------------------------------------------------------------------------------


def defers(rig, args, setup, **options):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, machine, tmp_path = rig
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, _, err)] = execute(lone, machine, work, [Call(args, **options)])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(args, code, err)


def a_note_with_a_byte_order_mark(work: Path) -> None:
    store_file("knowledge/queue/n1.md", "\ufeff" + note("queues#basics", "queue"))(work)


def a_symlinked_history(work: Path) -> None:
    (store_of(work) / "elsewhere").mkdir()
    try:
        (store_of(work) / ".split-history").symlink_to("elsewhere", target_is_directory=True)
    except OSError:
        pytest.skip("no right to make symbolic links here")


DEFERRED = {
    "an-unreadable-json": (preview(), raw_proposal("{not json")),
    "a-json-python-reads-more-of": (preview(), raw_proposal('{"a": NaN}')),
    # U+209D: a letter Unicode 16 added; the Pythons this port answers for disagree on its NFKD
    "a-child-heading-the-pythons-disagree-on": (preview(), "heading-unvouched"),
    "a-lost-figure": (preview(), "lost-figure"),
    "a-lost-reference": (preview(), "lost-reference"),
    "sources-that-miss-a-moved-note": (preview(), "short-sources"),
    "a-heading-in-the-text": (preview(), "heading-in-text"),
    "a-part-with-an-accent": (preview(), "accent-in-parent"),
    "a-synthesis-with-crlf": (preview(), "crlf-synthesis"),
    "a-note-with-a-byte-order-mark": (preview(), "bom-note"),
    "a-link-for-the-history": (apply(), "history-link"),
    "a-group-with-a-dash": (apply("--group", "-x"), "proposal"),
    "a-group-without-apply": (
        ["synthesis", "split", "--preview", PROPOSAL, "--group", GROUP],
        "proposal",
    ),
}


# What Python refuses and the binary words itself: the same answer and files as Python, an error line.
REFUSED_NATIVELY = {
    "an-absent-file": (preview(), together()),
    "a-folder-for-a-file": (
        preview(),
        together(lambda work: (work / "home" / "proj" / PROPOSAL).mkdir()),
    ),
    "a-file-that-is-not-utf8": (
        apply(),
        lambda work: (work / "home" / "proj" / PROPOSAL).write_bytes(b'{"a": "\xff"}'),
    ),
    "a-secret-in-the-child": (preview(), "secret"),
    "no-such-candidate": (preview(), "no-candidate"),
    "an-occupied-destination": (preview(), "occupied"),
    "an-apply-with-an-occupied-destination": (apply(), "occupied"),
    "a-part-that-is-a-summary": (preview(), "summary-part"),
    "a-missing-synthesis": (preview(), "missing-synthesis"),
    "sources-that-miss-a-moved-note": (preview(), "unsupported-note"),
}


def renewed(work: Path) -> None:
    """The `expected` digests of `p.json` made again from the files as they are."""
    path = work / "home" / "proj" / PROPOSAL
    data = json.loads(path.read_text("utf-8"))
    for rel in data["expected"]:
        file = store_of(work) / rel
        data["expected"][rel] = (
            hashlib.sha256(file.read_bytes()).hexdigest() if file.exists() else None
        )
    path.write_text(json.dumps(data), encoding="utf-8", newline="\n")


def deferral_setup(machine: Machine, case: str) -> Callable[[Path], None]:
    parent = {"parent_text": "Queues order work caf\u00e9.\n\nSources: experience 2026-11-30"}
    fields = {
        "heading-with-accent": {"child_heading": "Caf\u00e9 queue"},
        "heading-unvouched": {"child_heading": "Ca\u209d queue"},
        "secret": {"child_text": CHILD.replace("in turn", "in turn sk-ant-api03-abcdefghijklmnop")},
        "lost-figure": {"child_text": CHILD.replace("3 attempts", "some attempts")},
        "lost-reference": {"child_text": CHILD.replace(f" {LINKS[0]}", "")},
        "short-sources": {"child_text": CHILD.replace(f", {LINKS[5]}", "")},
        "heading-in-text": {"child_text": "## Extra\n\n" + CHILD},
        "accent-in-parent": parent,
        "no-candidate": {"topic": "vault"},
        "summary-part": {"part": "s:queues#summary"},
        "missing-synthesis": {"part": "s:nowhere#basics"},
        # the reference is kept by the parent: only the moved note's source is missing
        "unsupported-note": parent_with(
            f"Queues order work.\n\nSources: {LINKS[5]}", CHILD.replace(f", {LINKS[5]}", "")
        ),
    }
    if case in fields:
        return proposal_file(machine, fields[case])
    if case == "proposal":
        return proposal_file(machine)
    extra = {
        "crlf-synthesis": store_file("syntheses/queues.md", QUEUES.replace("\n", "\r\n")),
        "bom-note": a_note_with_a_byte_order_mark,
        "history-link": a_symlinked_history,
        "occupied": store_file("syntheses/queue.md", SHARDS.replace("[queue]", "[vault]")),
    }[case]
    if case == "bom-note":  # the proposal must see the store as it is
        return together(extra, proposal_file(machine))
    # made first (Python's `--candidate` refuses some of these stores), then the digests are renewed, so the
    # snapshot matches and the named trigger is what sends the call to Python
    return together(proposal_file(machine), extra, renewed)


@pytest.mark.parametrize("case", REFUSED_NATIVELY, ids=str)
def test_a_refusal_of_python_is_answered_as_python_answers_it(case, lone, machine, tmp_path):
    args, setup = REFUSED_NATIVELY[case]
    if isinstance(setup, str):
        setup = deferral_setup(machine, setup)
    (code, out, err), _ = run_both(lone, machine, tmp_path, args, setup, journal_left=True)
    assert (code, out) == (2, "") and err.startswith("mem: "), (code, out, err)


def test_a_child_heading_with_an_accent_is_split_as_python_splits_it(lone, machine, tmp_path):
    """The accent goes into the `See also` link label of the parent: a part judged natively (`sources.rs`)."""
    run_both(lone, machine, tmp_path, preview(), deferral_setup(machine, "heading-with-accent"))


ANSWERED = {
    "a-child-heading-the-pythons-disagree-on": (
        2,
        "the forbidden terms cannot be searched in the proposal",
    ),
    "a-heading-in-the-text": (2, "holds a `## ` heading"),
    "a-json-python-reads-more-of": (2, "is not valid JSON"),
    "a-link-for-the-history": (2, ".split-history or a receipt in it is a link"),
    "a-lost-figure": (2, "missing figure: 3"),
    "a-lost-reference": (2, "knowledge/queue/n0.md"),
    "a-note-with-a-byte-order-mark": (0, '"original"'),
    "a-part-with-an-accent": (0, '"original"'),
    "a-synthesis-with-crlf": (2, "syntheses/queues.md has CRLF line ends"),
    "an-unreadable-json": (2, "is not valid JSON"),
    "sources-that-miss-a-moved-note": (2, "knowledge/queue/n5.md"),
}


@pytest.mark.parametrize("case", DEFERRED, ids=str)
def test_what_the_binary_leaves_to_python_is_left_before_any_write(case, lone, machine, tmp_path):
    args, setup = DEFERRED[case]
    if isinstance(setup, str):
        setup = deferral_setup(machine, setup)
    if case in ANSWERED:
        answered(lone, machine, tmp_path, Call(args), setup, *ANSWERED[case])
        return
    defers((lone, machine, tmp_path), args, setup)


def test_a_sandboxed_session_is_answered_as_python_answers(lone, machine, tmp_path):
    run_both(
        lone,
        machine,
        tmp_path,
        apply(),
        proposal_file(machine),
        random_group=True,
        env={"MEM_SANDBOX": "1"},
    )


# --- the checks that decide between the two answers -------------------------------------------------------------


def either(lone, machine, tmp_path, args, setup) -> str:
    """Python's answer, then the binary's: equal when the binary answers, untouched machine when it defers."""
    work = reset(machine, tmp_path / "py")
    setup(work)
    [py_run] = execute([str(LAUNCHER)], machine, work, [Call(args)])
    py_files = snapshot(work)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(args)])
    if "mem-py" in err:
        assert snapshot(work) == before, "the binary wrote before it deferred"
        return "deferred"
    assert (code, out, err) == py_run
    assert snapshot(work) == py_files
    return "answered"


def child_with(old: str, new: str) -> dict[str, str]:
    return {"child_text": CHILD.replace(old, new)}


def parent_with(parent: str, child: str) -> dict[str, str]:
    return {"parent_text": parent, "child_text": child}


FIGURES = {
    "kept": ({}, "answered"),
    "a-figure-twice": (child_with("in turn", "in turn 3"), "answered"),
    "a-figure-lost": (child_with("across 4 nodes", "across all nodes"), "answered"),
    "a-figure-turned-into-a-percentage": (
        child_with("across 4 nodes", "across 4% nodes"),
        "answered",
    ),
    "a-figure-moved-to-a-url": (
        child_with("across 4 nodes", "across https://example.org/4 nodes"),
        "answered",
    ),
    "a-figure-in-a-label": (
        child_with(f"nodes {LINKS[2]}", f"nodes [4]({LINKS[2].split('(')[1]}"),
        "answered",
    ),
    "a-figure-moved-to-the-parent": (
        parent_with(
            f"Queues order work. Retries use 3 attempts {LINKS[1]}.\n\nSources: {LINKS[1]}",
            CHILD.replace(f"Retries use 3 attempts {LINKS[1]}. ", ""),
        ),
        "answered",
    ),
    "a-figure-split-across-the-parts": (
        parent_with(
            f"Queues order work. Retries use 3 attempts {LINKS[1]}.\n\nSources: {', '.join(LINKS)}",
            CHILD,
        ),
        "answered",
    ),
    "a-reference-lost": (child_with(f" {LINKS[1]}", ""), "answered"),
    "a-source-lost": (child_with(f", {LINKS[3]}", ""), "answered"),
    "a-signed-figure": (child_with("3 attempts", "3 attempts and -2 errors"), "answered"),
}


@pytest.mark.parametrize("case", FIGURES, ids=str)
def test_the_conservation_check_agrees_with_python(case, lone, machine, tmp_path):
    fields, expected = FIGURES[case]
    answer = either(lone, machine, tmp_path, preview(), proposal_file(machine, fields))
    assert answer == expected


# --- --undo and --status over a split --------------------------------------------------------------------------------

STATUS = [*SPLIT, "--status"]
RECEIPT_REL = f".split-history/{GROUP}.json"


def undo(group: str = GROUP) -> list[str]:
    return [*SPLIT, "--undo", group]


def ran(command, machine: Machine, work: Path, args: list[str]) -> tuple[int, str, str]:
    [result] = execute(command, machine, work, [Call(args)])
    return result


def applied_by(command, machine: Machine) -> Callable[[Path], None]:
    """A split under `GROUP`, applied by the given implementation."""
    with_proposal = proposal_file(machine)

    def setup(work: Path) -> None:
        with_proposal(work)
        code, _, err = ran(command, machine, work, apply("--group", GROUP))
        assert code == 0, err

    return setup


def assert_split_undone(work: Path) -> None:
    store = store_of(work)
    assert (store / "syntheses" / "queues.md").read_text("utf-8") == QUEUES
    assert not (store / "syntheses" / "queue.md").exists()
    assert (store / "knowledge/queue/n0.md").read_text("utf-8") == note("queues#basics", "queue")
    assert json.loads((store / RECEIPT_REL).read_text("utf-8"))["state"] == "undone"


@pytest.mark.parametrize("by", ["rust", "python"])
def test_an_undo_puts_back_a_split_of_either_engine(by, lone, machine, tmp_path):
    command = lone if by == "rust" else [str(LAUNCHER)]
    result, work = run_both(lone, machine, tmp_path, undo(), applied_by(command, machine))
    assert result == (0, "undone\n", "")
    assert_split_undone(work)


def test_python_undoes_a_split_the_binary_applied(lone, machine, tmp_path):
    work = reset(machine, tmp_path / "m")
    applied_by(lone, machine)(work)
    assert ran([str(LAUNCHER)], machine, work, undo()) == (0, "undone\n", "")
    assert_split_undone(work)


def undone(machine: Machine) -> Callable[[Path], None]:
    split = applied_by([str(LAUNCHER)], machine)

    def setup(work: Path) -> None:
        split(work)
        assert ran([str(LAUNCHER)], machine, work, undo())[0] == 0

    return setup


def changed_after(machine: Machine, rel: str) -> Callable[[Path], None]:
    split = applied_by([str(LAUNCHER)], machine)

    def setup(work: Path) -> None:
        split(work)
        with (store_of(work) / rel).open("a", encoding="utf-8", newline="\n") as file:
            file.write("\nedited\n")

    return setup


def damaged(machine: Machine, change: Callable[[str], str]) -> Callable[[Path], None]:
    split = applied_by([str(LAUNCHER)], machine)

    def setup(work: Path) -> None:
        split(work)
        path = store_of(work) / RECEIPT_REL
        path.write_text(change(path.read_text("utf-8")), encoding="utf-8", newline="\n")

    return setup


def naming(machine: Machine, member: str) -> Callable[[Path], None]:
    """The receipt of a split whose new synthesis is named `member` instead."""
    quoted = json.dumps("syntheses/queue.md")
    return damaged(machine, lambda text: text.replace(quoted, json.dumps(member)))


def under_a_linked_folder(machine: Machine) -> Callable[[Path], None]:
    """A split whose moved notes now sit behind a folder that is a symlink."""
    split = applied_by([str(LAUNCHER)], machine)

    def setup(work: Path) -> None:
        split(work)
        folder = store_of(work) / "knowledge" / "queue"
        real = folder.rename(folder.with_name("real-queue"))
        try:
            folder.symlink_to(real.name, target_is_directory=True)
        except OSError:
            pytest.skip("this machine cannot make symlinks")

    return setup


UNDO_REFUSED = {
    "a-member-above-the-store": (lambda m: naming(m, "../x.md"), GROUP, "../x.md"),
    "an-absolute-member": (lambda m: naming(m, "/nowhere/x.md"), GROUP, "/nowhere/x.md"),
    "a-member-spelled-with-a-backslash": (
        lambda m: naming(m, "syntheses\\x.md"),
        GROUP,
        "syntheses\\x.md",
    ),
    "a-member-under-a-linked-folder": (under_a_linked_folder, GROUP, "symlink"),
    "already-undone": (undone, GROUP, GROUP),
    "an-edited-new-synthesis": (
        lambda m: changed_after(m, "syntheses/queue.md"),
        GROUP,
        "syntheses/queue.md",
    ),
    "an-edited-moved-note": (
        lambda m: changed_after(m, "knowledge/queue/n3.md"),
        GROUP,
        "knowledge/queue/n3.md",
    ),
    "an-unknown-group": (lambda m: applied_by([str(LAUNCHER)], m), "f" * 32, "f" * 32),
    "a-group-on-a-store-never-split": (lambda _: lambda work: None, GROUP, GROUP),
    "an-invalid-group": (lambda m: applied_by([str(LAUNCHER)], m), "nope", "invalid split group"),
    "a-receipt-that-is-not-json": (lambda m: damaged(m, lambda _: "{"), GROUP, GROUP),
    "a-receipt-with-a-wrong-digest": (
        lambda m: damaged(m, lambda t: t.replace('"digest": "', '"digest": "0', 1)),
        GROUP,
        "digest",
    ),
    "a-receipt-of-another-state": (
        lambda m: damaged(m, lambda t: t.replace('"applied"', '"half"')),
        GROUP,
        "receipt",
    ),
    "a-receipt-naming-a-file-outside": (
        lambda m: damaged(m, lambda t: t.replace("syntheses/queue.md", "topics.yaml")),
        GROUP,
        "topics.yaml",
    ),
    "a-recovery-pending": (
        lambda m: together(
            applied_by([str(LAUNCHER)], m), store_file(".split-recovery/journal.json", "{}")
        ),
        GROUP,
        "pending",
    ),
}


def refused_both(lone, machine, tmp_path, args, setup) -> str:
    """Both engines refuse with exit 2 and leave the same machine (Python's lock folder may be new); the error of
    the binary."""
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        before = snapshot(store_of(work))
        code, out, err = ran(command, machine, work, args)
        after = snapshot(store_of(work))
        assert (code, out) == (2, "") and err.startswith("mem: "), (code, out, err)
        changed = {
            name for name in before.keys() | after.keys() if before.get(name) != after.get(name)
        }
        assert all(name.startswith(".split-recovery") for name in changed), changed
        outcomes.append((snapshot(work), err))
    (py_files, _), (rs_files, err) = outcomes
    assert rs_files == py_files
    return err


@pytest.mark.parametrize("case", UNDO_REFUSED, ids=str)
def test_an_undo_that_cannot_be_exact_is_refused_without_a_write(case, lone, machine, tmp_path):
    setup, group, named = UNDO_REFUSED[case]
    assert named in refused_both(lone, machine, tmp_path, undo(group), setup(machine))


def test_an_undo_with_a_group_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    setup = applied_by([str(LAUNCHER)], machine)
    result, _ = run_both(lone, machine, tmp_path, [*undo(), "--group", GROUP], setup)
    assert result == (2, "", "mem: --group goes with --apply\n")


@pytest.mark.parametrize("mode", ["--status", "--recover"], ids=["status", "recover"])
def test_an_undo_beside_another_mode_is_a_usage_error_that_writes_nothing(
    mode, lone, beside, machine, tmp_path
):
    args = [*undo(), mode]
    for command in (beside, lone):
        work = reset(machine, tmp_path / "m")
        applied_by([str(LAUNCHER)], machine)(work)
        before = snapshot(work)
        code, out, err = ran(command, machine, work, args)
        assert snapshot(work) == before
        assert not out
        assert handed_over(args, code, err) or (command is beside and code == 2)


@pytest.mark.parametrize("by", ["rust", "python"])
def test_the_status_lists_a_split_of_either_engine(by, lone, machine, tmp_path):
    command = lone if by == "rust" else [str(LAUNCHER)]
    result, _ = run_both(lone, machine, tmp_path, STATUS, applied_by(command, machine))
    assert result == (0, f'{{"pending": false, "groups": ["{GROUP}"]}}\n', "")


def test_the_status_leaves_out_an_undone_split(lone, machine, tmp_path):
    result, _ = run_both(lone, machine, tmp_path, STATUS, undone(machine))
    assert result == (0, '{"pending": false, "groups": []}\n', "")


def test_the_status_reports_a_pending_journal_before_it_reads_receipts(lone, machine, tmp_path):
    setup = together(
        damaged(machine, lambda _: "{"), store_file(".split-recovery/journal.json", "{}")
    )
    result, _ = run_both(lone, machine, tmp_path, STATUS, setup, journal_left=True)
    assert result == (0, '{"pending": true, "groups": []}\n', "")


def test_the_status_refuses_a_damaged_receipt(lone, machine, tmp_path):
    refused_both(lone, machine, tmp_path, STATUS, damaged(machine, lambda _: "[]"))
