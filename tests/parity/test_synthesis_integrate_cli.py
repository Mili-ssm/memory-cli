"""Differential test of the native `mem synthesis integrate FILE` for `append` and `unit N` rows against the Python launcher (Task 14, P6a2, P6b).

One machine is built once: a store with syntheses whose parts take notes (one of them already has a member note with
a stamp), knowledge notes in every state a row can meet, and a project. Each case resets a copy, runs the command
through `mem-py`, resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder under
the machine (the journal folder with its lock file included) are compared; `.curation-log` with its stamps masked.
Cases without a non-empty `--group` mask the random group in the output and in the log (the only difference allowed). The native
cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes
nothing before it hands the call to Python (a `unit N` row on a part it cannot read as Python does, odd argument forms, a store this port reads
differently).
"""

from __future__ import annotations

import base64
import contextlib
import hashlib
import json
import re
import sys
from typing import TYPE_CHECKING, Any

import pytest
from integrate.integrate_store import PART
from memory_cli.core.platform import locks
from memory_cli.syntheses import units
from parity.usage_parity import assert_same_outcomes, handed_over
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
from support.privileges import running_as_root

if TYPE_CHECKING:
    from collections.abc import Callable, Generator
    from pathlib import Path

pytestmark = pytest.mark.slow

GROUP = "a" * 32
JOURNAL = ".integrate-recovery"
LOG = ".curation-log"
EXISTING_REL = "knowledge/computing/existing-note.md"
PLAIN = "Plain fact one.\n\nSources: experience 2026-11-30"
LISTED = "Listed fact.\n\nSources: [n9](../knowledge/queue/n9.md)"
RAW_GROUP = re.compile(r"[0-9a-f]{32}")


def note(claim: str, extra: str = "", topics: str = "queue") -> str:
    return (
        f"---\nclaim: {claim}\ntopics: [{topics}]\nconfidence: high\nlevel: basic\n{extra}"
        "origin: research\nupdated: '2026-12-01'\n---\n\n## Claim\n\nA claim.\n"
    )


def synthesis(*parts: tuple[str, str], topics: str = "queue") -> str:
    sections = "".join(f"## {heading}\n\n{text}\n\n" for heading, text in parts)
    return (
        f"---\ntitle: Queues\ntopics: [{topics}]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n"
        f"## Summary\n\nWhat it says.\n\n{sections}"
    ).rstrip("\n") + "\n"


def member() -> str:
    stamp = units.note_fingerprint(PART, "../" + EXISTING_REL)
    extra = f'part_of: "queues#basics"\npart_of_hash: "{stamp}"\n'
    return note("Existing claim", extra, "computing")


M2 = "../knowledge/queue/m2.md"
M3 = "../knowledge/queue/m3.md"
MIXED = (
    f"Fact one.[m2]({M2}) Fact two.[m3]({M3})\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\n"
    f"Sources: [m2]({M2}), [m3]({M3})"
)
N5 = "../knowledge/queue/n5.md"
CITED = f"Cited fact.[n5]({N5})\n\nSources: [n5]({N5})"
QUEUES = synthesis(
    ("Basics", PART),
    ("Plain", PLAIN),
    ("Listed", LISTED),
    ("Other", PLAIN),
    ("Mixed", MIXED),
    ("Cited", CITED),
)
NOTES = {
    EXISTING_REL: member(),
    "knowledge/queue/n1.md": note("Rust moves values by default."),
    "knowledge/queue/n2.md": note("Borrowing lends a value."),
    "knowledge/queue/n3.md": note("Queues are fair."),
    "knowledge/queue/n5.md": note("Cited already."),
    "knowledge/queue/n9.md": note("Listed already."),
    "knowledge/queue/superseded.md": note("Old claim.", "superseded_by: n1\n"),
    "knowledge/queue/disputed.md": note("Doubtful claim.", "disputed: true\n"),
    "knowledge/queue/joined.md": note("Joined claim.", 'part_of: "queues#plain"\n'),
    "knowledge/queue/empty.md": note('""'),
    "knowledge/queue/secret.md": note("The key is AKIAIOSFODNN7EXAMPLE here."),
    "knowledge/queue/colon.md": note('"It lists:"'),
    "knowledge/queue/brackets.md": note('"It has [brackets] inside."'),
    "knowledge/queue/two.md": note("First sentence. Second sentence."),
    "knowledge/queue/banned.md": note("Contains the zzbanned word."),
    "knowledge/queue/mapless.md": "---\n- a\n---\n\nbody\n",
    "knowledge/a/dup.md": note("Duplicate one."),
    "knowledge/b/dup.md": note("Duplicate two."),
    "knowledge/queue/m2.md": note(
        "Member two.",
        f'part_of: "queues#mixed"\npart_of_hash: "{units.note_fingerprint(MIXED, M2)}"\n',
    ),
    "knowledge/queue/m3.md": note(
        "Member three.", f'part_of: "queues#mixed"\npart_of_hash: "{units.fingerprint(MIXED)}"\n'
    ),
    "knowledge/queue/m4.md": note(
        "Member four.", 'part_of: "queues#mixed"\npart_of_hash: "0123456789"\n'
    ),
    "literature/queue/paper.md": "---\ntitle: A paper\ntopics: [queue]\n---\n\nx\n",
}


def build(root: Path) -> Machine:
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    store = machine.store
    store.mkdir(parents=True)
    (store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (store / "topics.yaml").write_text("queue: {}\ncomputing: {}\n", encoding="utf-8", newline="\n")
    dups = synthesis(("Same", PLAIN), ("Same", PLAIN))
    stacks = synthesis(("Plain", PLAIN))
    files = {
        "syntheses/queues.md": QUEUES,
        "syntheses/dups.md": dups,
        "syntheses/stacks.md": stacks,
        **NOTES,
    }
    for rel, text in files.items():
        (store / rel).parent.mkdir(parents=True, exist_ok=True)
        (store / rel).write_text(text, encoding="utf-8", newline="\n")
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("integrate-rows-cli"))


def store_of(work: Path) -> Path:
    return work / "home" / "store"


def rows_path(work: Path) -> Path:
    return work / "home" / "rows.txt"


def fp(text: str) -> str:
    return units.fingerprint(text)


def row(
    note_name: str, part: str = "plain", text: str = PLAIN, synthesis_name: str = "queues"
) -> str:
    return f"{note_name} | s:{synthesis_name}#{part} | append | {fp(text)}"


def unit_row(
    note_name: str,
    unit: int,
    part: str = "plain",
    text: str = PLAIN,
    synthesis_name: str = "queues",
) -> str:
    return f"{note_name} | s:{synthesis_name}#{part} | unit {unit} | {fp(text)}"


def write_rows(*lines: str, raw: bytes | None = None) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        rows_path(work).write_bytes(raw if raw is not None else ("\n".join(lines) + "\n").encode())

    return setup


def store_file(rel: str, text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def together(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def terms(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    return setup


def args_for(work: Path, *extra: str) -> list[str]:
    return ["synthesis", "integrate", str(rows_path(work)), *extra]


def masked(files: dict[str, Any], *, group: bool) -> dict[str, Any]:
    out = dict(files)
    for name, data in files.items():
        if name.endswith(LOG) and isinstance(data, bytes):
            stamped = re.sub(rb'("t": ")[^"]*"', rb'\1T"', data)
            out[name] = (
                re.sub(rb'("group": ")[0-9a-f]{32}"', rb'\1G"', stamped) if group else stamped
            )
    return out


def unrandom(text: str, *, group: bool) -> str:
    text = re.sub(r"\.[A-Za-z0-9_]+\.tmp'", ".R.tmp'", text)
    return re.sub(r"(group\t)[0-9a-f]{32}", r"\1G", text) if group else text


def usage_lines(files: dict[str, Any]) -> dict[str, Any]:
    """The usage log holds the real time (`t`) in Python and the pinned one in Rust: only its shape is compared."""
    return {
        name: re.sub(rb'("t": ")[^"]*"', rb'\1T"', data)
        if name.endswith("log.jsonl") and isinstance(data, bytes)
        else data
        for name, data in files.items()
    }


@contextlib.contextmanager
def held(work: Path, taken: bool) -> Generator[None, None, None]:
    """The journal lock of the copy held by this process while the command runs."""
    if not taken:
        yield
        return
    folder = store_of(work) / JOURNAL
    folder.mkdir(mode=0o700, exist_ok=True)
    fd = locks.open_lock(folder / "run.lock")
    locks.try_lock(fd)
    try:
        yield
    finally:
        locks.release(fd)


def random_group(argv: list[str]) -> bool:
    """Whether the call leaves the group to chance: no `--group`, or an empty one (Python's `args.group or uuid4`)."""
    given = [argv[i + 1] for i, word in enumerate(argv[:-1]) if word in {"--group", "--grou"}]
    given += [word.removeprefix("--group=") for word in argv if word.startswith("--group=")]
    return not any(given)


def run_one(lone, machine, tmp_path, setup, extra=(), *, busy=False, args=None):  # ruff: ignore[too-many-arguments]
    """Both implementations on a copy each; every result and the whole machine afterwards must be equal."""
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        call = Call(args(work) if args is not None else args_for(work, *extra))
        group = random_group(call.args)
        with held(work, busy):
            results = execute(command, machine, work, [call])
        results = [(c, unrandom(o, group=group), unrandom(e, group=group)) for c, o, e in results]
        outcomes.append((results, usage_lines(masked(snapshot(work), group=group))))
    python, rust = outcomes
    assert_same_outcomes([call.args], rust[0], python[0])
    assert rust[1] == python[1]
    return rust[0][0], rust[1]


@pytest.mark.parametrize(
    "extra",
    [
        "## Résumé\n\nText.\n",
        "## 日本語 😀\n\nText.\n",
        "## Pla\u0131 \u00df \ufb01 e\u0301 \u0130 \uff21\n\nText.\n",
        "## \u0131\n\nText.\n",
    ],
)
def test_a_synthesis_with_a_unicode_heading_is_integrated_as_python_integrates_it(
    extra, lone, machine, tmp_path
):
    setup = together(write_rows(row("n1")), store_file("syntheses/queues.md", QUEUES + extra))
    run_one(lone, machine, tmp_path, setup, ["--group", GROUP])


def test_an_append_joins_the_note_to_the_part_and_is_logged(lone, machine, tmp_path):
    (code, out, err), files = run_one(
        lone, machine, tmp_path, write_rows(row("n1")), ["--group", GROUP]
    )
    assert (code, err) == (0, "")
    assert out.splitlines() == [
        "applied\tn1\ts:queues#plain\tappend",
        "s:queues: appended 1, referenced 0, refused 0",
        f"group\t{GROUP}",
    ]
    assert f"home/store/{JOURNAL}/journal.json" not in files
    assert f"home/store/{JOURNAL}/run.lock" in files


def test_a_random_group_is_a_valid_one_and_the_rest_is_equal(lone, machine, tmp_path):
    (code, out, _), files = run_one(lone, machine, tmp_path, write_rows(row("n1")))
    assert code == 0 and re.search(r"group\tG", out)
    log = files["home/store/" + LOG]
    assert isinstance(log, bytes) and log.count(b'"group": "G"') == 2


def test_a_part_with_a_member_note_restamps_it(lone, machine, tmp_path):
    (code, out, _), files = run_one(
        lone, machine, tmp_path, write_rows(row("n1", "basics", PART)), ["--group", GROUP]
    )
    assert code == 0 and out.startswith("applied\tn1\ts:queues#basics\tappend")
    log = files["home/store/" + LOG]
    assert isinstance(log, bytes) and EXISTING_REL.encode() in log


def test_rows_for_two_parts_and_a_listed_note_in_one_file(lone, machine, tmp_path):
    rows = [
        row("n1"),
        row("n2", "other"),
        row("n3", "plain"),
        row("n9", "listed", LISTED),
        row("missing"),
        row("n1", "other"),
    ]
    (code, out, _), _ = run_one(lone, machine, tmp_path, write_rows(*rows), ["--group", GROUP])
    assert code == 0 and "refused\tn1\tnamed twice in the file" in out


def test_members_of_a_part_are_restamped_by_their_kind_of_stamp(lone, machine, tmp_path):
    (code, out, _), files = run_one(
        lone,
        machine,
        tmp_path,
        write_rows(row("n1", "mixed", MIXED), row("n2", "mixed", MIXED)),
        ["--group", GROUP],
    )
    assert code == 0 and out.count("applied") == 2
    log = files["home/store/" + LOG]
    assert isinstance(log, bytes)
    assert b"knowledge/queue/m2.md" in log and b"knowledge/queue/m3.md" in log
    assert b"knowledge/queue/m4.md" not in log


def test_a_unit_row_on_a_listed_source_adds_the_reference(lone, machine, tmp_path):
    (code, out, err), files = run_one(
        lone, machine, tmp_path, write_rows(unit_row("n9", 1, "listed", LISTED)), ["--group", GROUP]
    )
    assert (code, err) == (0, "")
    assert out.splitlines() == [
        "applied\tn9\ts:queues#listed\tunit 1",
        "s:queues: appended 0, referenced 1, refused 0",
        f"group\t{GROUP}",
    ]
    queues = files["home/store/syntheses/queues.md"]
    assert "Listed fact. [n9](../knowledge/queue/n9.md)\\n" in repr(queues)


def test_a_unit_row_on_an_unlisted_source_lists_it_first(lone, machine, tmp_path):
    (code, out, err), files = run_one(
        lone, machine, tmp_path, write_rows(unit_row("n1", 1)), ["--group", GROUP]
    )
    assert (code, err) == (0, "")
    assert out.splitlines() == [
        "applied\tn1\ts:queues#plain\tunit 1",
        "s:queues: appended 0, referenced 1, refused 0",
        f"group\t{GROUP}",
    ]
    queues = files["home/store/syntheses/queues.md"]
    assert "Plain fact one. [n1](../knowledge/queue/n1.md)\\n" in repr(queues)
    assert "Sources: experience 2026-11-30, [n1](../knowledge/queue/n1.md)\\n" in repr(queues)


def test_append_and_unit_rows_on_one_part_and_on_two_syntheses(lone, machine, tmp_path):
    rows = [
        row("n1"),
        unit_row("n2", 1),
        unit_row("n3", 1, synthesis_name="stacks"),
        row("n9", "listed", LISTED),
        unit_row("n5", 9),
    ]
    (code, out, err), _ = run_one(lone, machine, tmp_path, write_rows(*rows), ["--group", GROUP])
    assert (code, err) == (0, "")
    assert out.splitlines() == [
        "applied\tn1\ts:queues#plain\tappend",
        "applied\tn2\ts:queues#plain\tunit 1",
        "applied\tn3\ts:stacks#plain\tunit 1",
        "applied\tn9\ts:queues#listed\tappend",
        "refused\tn5\tno such unit 9",
        "s:queues: appended 2, referenced 1, refused 1",
        "s:stacks: appended 0, referenced 1, refused 0",
        f"group\t{GROUP}",
    ]


UNIT_REFUSED = {
    "no such unit": (unit_row("n1", 2), "no such unit 2"),
    "a unit number that is no machine integer": (
        f"n1 | s:queues#plain | unit {'9' * 30} | {fp(PLAIN)}",
        f"no such unit {'9' * 30}",
    ),
    "already carries": (
        unit_row("n5", 1, "cited", CITED),
        f"unit 1 already carries {N5}",
    ),
    "a table row": (unit_row("n1", 3, "mixed", MIXED), "unit 3 is a table row"),
    "part changed": (
        f"n1 | s:queues#plain | unit 1 | {'0' * 10}",
        "part changed since it was read",
    ),
    "claim empty": (unit_row("empty", 1), "claim is empty"),
    "already part": (unit_row("joined", 1), "already part of a synthesis"),
}


@pytest.mark.parametrize("name", list(UNIT_REFUSED))
def test_each_unit_row_refusal(name, lone, machine, tmp_path):
    line, reason = UNIT_REFUSED[name]
    (code, out, err), _ = run_one(lone, machine, tmp_path, write_rows(line), ["--group", GROUP])
    refused = [ln for ln in out.splitlines() if ln.startswith("refused\t")]
    assert (code, err) == (0, "")
    assert [ln.split("\t", 2)[2] for ln in refused] == [reason]
    assert "applied" not in out


REFUSED = {
    "no such note": (row("nobody"), "no such note"),
    "ambiguous note": (row("dup"), "ambiguous note"),
    "not a knowledge note": (row("paper"), "not a knowledge note"),
    "a note that is no mapping": (row("mapless"), "not a knowledge note"),
    "already part": (row("joined"), "already part of a synthesis"),
    "superseded": (row("superseded"), "superseded"),
    "disputed": (row("disputed"), "disputed"),
    "no synthesis": (
        row("n1", "plain", synthesis_name="nothing"),
        "s:nothing#plain must name an existing synthesis section: s:<handle>#<section handle>",
    ),
    "no section": (row("n1", "nothing"), "no section nothing in s:queues"),
    "summary": (row("n1", "summary", "What it says."), "the part 'summary' cannot take a note"),
    "repeated heading": (
        row("n1", "same", synthesis_name="dups"),
        "the part 'same' cannot take a note",
    ),
    "part changed": (
        f"n1 | s:queues#plain | append | {'0' * 10}",
        "part changed since it was read",
    ),
    "claim empty": (row("empty"), "claim is empty"),
    "secret": (row("secret"), "secret in the claim"),
    "colon": (row("colon"), "claim ends with a colon"),
    "brackets": (row("brackets"), "claim holds brackets"),
    "two sentences": (row("two"), "claim is not one sentence"),
    "forbidden term": (row("banned"), "forbidden term in the claim"),
}


@pytest.mark.parametrize("name", list(REFUSED))
def test_each_refusal_kind(name, lone, machine, tmp_path):
    line, reason = REFUSED[name]
    setup = together(write_rows(line), terms("zzbanned\n"))
    (code, out, err), _ = run_one(lone, machine, tmp_path, setup, ["--group", GROUP])
    refused = [ln for ln in out.splitlines() if ln.startswith("refused\t")]
    assert (code, err) == (0, "")
    assert [ln.split("\t", 2)[2] for ln in refused] == [reason]
    assert "applied" not in out


BAD_LINES = (
    "mem: line 1: not `NOTE | s:HANDLE#SECTION | append | FINGERPRINT` or `... | unit N | ...`: bad line\n"
    "mem: line 2: not `NOTE | s:HANDLE#SECTION | append | FINGERPRINT` or `... | unit N | ...`: "
    "n1 | s:queues#plain | append | zz\n"
)


@pytest.mark.parametrize(
    "case",
    [
        ("lines", "bad line\nn1 | s:queues#plain | append | zz\n"),
        ("blank", "\n# only a comment\n\n"),
        ("empty-file", ""),
    ],
    ids=lambda case: case[0],
)
def test_malformed_lines_and_no_rows(case, lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone, machine, tmp_path, write_rows(raw=case[1].encode()), ["--group", GROUP]
    )
    expected = (2, "", BAD_LINES) if case[0] == "lines" else (0, "no rows\n", "")
    assert (code, out, err) == expected


def test_a_bad_group_and_a_committed_one_are_refused(lone, machine, tmp_path):
    setup = write_rows(row("n1"))
    (code, _, err), _ = run_one(lone, machine, tmp_path, setup, ["--group", "XYZ"])
    assert (code, err) == (2, "mem: invalid integration group\n")
    log = json.dumps({
        "t": "x",
        "action": "integrate",
        "handle": "a",
        "group": GROUP,
        "before": "",
        "after": "",
    })
    seeded = together(setup, store_file(LOG, log + "\n"))
    (code, _, err), _ = run_one(lone, machine, tmp_path, seeded, ["--group", GROUP])
    assert (code, err) == (2, "mem: integration group already committed\n")
    other = together(setup, store_file(LOG, "not json\n" + log.replace(GROUP, "b" * 32) + "\n"))
    (code, _, _), _ = run_one(lone, machine, tmp_path, other, ["--group", GROUP])
    assert code == 0


def test_an_empty_group_is_no_group(lone, machine, tmp_path):
    (code, out, err), _ = run_one(lone, machine, tmp_path, write_rows(row("n1")), ["--group", ""])
    assert (code, err) == (0, "") and re.search(r"group\tG", out)


def test_a_pending_journal_is_refused(lone, machine, tmp_path):
    setup = together(write_rows(row("n1")), store_file(f"{JOURNAL}/journal.json", "{}"))
    (code, _, err), _ = run_one(lone, machine, tmp_path, setup, ["--group", GROUP])
    assert (code, err) == (2, "mem: integration recovery is pending\n")


def test_a_busy_lock_changes_nothing(lone, machine, tmp_path):
    (code, _, err), _ = run_one(
        lone, machine, tmp_path, write_rows(row("n1")), ["--group", GROUP], busy=True
    )
    assert (code, err) == (2, "mem: another file operation or recovery is running\n")


ROLLED_BACK = "knowledge/queue/n1.md"


def pending_journal(
    text: str | None = None, *, current: str = "changed\n"
) -> Callable[[Path], None]:
    """A version 2 journal that puts `ROLLED_BACK` back to its stored text; `current` is what the file holds now,
    `text` replaces the journal's own text."""

    def setup(work: Path) -> None:
        path = store_of(work) / ROLLED_BACK
        entry = {
            "path": ROLLED_BACK,
            "original": base64.b64encode(path.read_bytes()).decode(),
            "after": hashlib.sha256(b"changed\n").hexdigest(),
        }
        path.write_text(current, encoding="utf-8", newline="\n")
        body = text if text is not None else json.dumps({"version": 2, "entries": [entry]})
        store_file(f"{JOURNAL}/journal.json", body)(work)

    return setup


def recover_call(*words: str) -> Callable[[Path], list[str]]:
    return lambda _: ["synthesis", "integrate", *words]


RECOVERED = {
    "nothing-to-recover": (None, "nothing to recover\n", 0),
    "a-pending-journal-is-rolled-back": (pending_journal(), "recovered\n", 0),
    "a-journal-already-rolled-back": (
        pending_journal(current="same\n", text='{"version": 2, "entries": []}'),
        "recovered\n",
        0,
    ),
}
REFUSED_JOURNALS = {
    "a-journal-of-another-shape": pending_journal("{}"),
    "a-journal-of-another-version": pending_journal('{"version": 1, "entries": []}'),
    "a-journal-that-is-a-list": pending_journal("[]"),
    "an-entry-that-is-no-object": pending_journal('{"version": 2, "entries": [1]}'),
    "an-entry-without-an-original": pending_journal(
        '{"version": 2, "entries": [{"path": "knowledge/queue/n1.md", "after": null}]}'
    ),
    "a-file-changed-since": pending_journal(current="someone else\n"),
    "a-journal-that-is-a-folder": lambda work: (store_of(work) / JOURNAL / "journal.json").mkdir(
        parents=True
    ),
}


@pytest.mark.parametrize("case", RECOVERED, ids=str)
def test_recover_answers_as_python_answers(case, lone, machine, tmp_path):
    setup, expected_out, expected_code = RECOVERED[case]
    (code, out, err), files = run_one(
        lone, machine, tmp_path, setup or (lambda _: None), args=recover_call("--recover")
    )
    assert (code, out, err) == (expected_code, expected_out, "")
    assert f"home/store/{JOURNAL}/journal.json" not in files
    if setup is not None and "pending" in case:
        assert (
            files["home/store/" + ROLLED_BACK]
            == snapshot(machine.root)["home/store/" + ROLLED_BACK]
        )


@pytest.mark.parametrize("case", REFUSED_JOURNALS, ids=str)
def test_recover_refuses_a_journal_as_python_refuses_it(case, lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone, machine, tmp_path, REFUSED_JOURNALS[case], args=recover_call("--recover")
    )
    assert (code, out) == (2, "") and err.startswith("mem: "), (code, out, err)


def test_recover_with_a_busy_lock_changes_nothing(lone, machine, tmp_path):
    (code, _, err), _ = run_one(
        lone, machine, tmp_path, pending_journal(), args=recover_call("--recover"), busy=True
    )
    assert (code, err) == (2, "mem: another file operation or recovery is running\n")


@pytest.mark.parametrize(
    "words",
    [
        ["--recover", "--candidates"],
        ["--recover", "--group", GROUP],
        ["--recover", "--expect-notes", "{}"],
        ["--group", GROUP, "--recover"],
    ],
    ids=" ".join,
)
def test_recover_mixed_with_another_form_is_refused(words, lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone, machine, tmp_path, pending_journal(), args=recover_call(*words)
    )
    assert (code, out, err) == (2, "", "mem: give a rows file or --candidates, not both\n")


@pytest.mark.parametrize("option", ["--group", "--expect-notes"])
def test_recover_with_an_empty_option_value_still_recovers(option, lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone, machine, tmp_path, pending_journal(), args=recover_call("--recover", option, "")
    )
    assert (code, out, err) == (0, "recovered\n", "")


def test_recover_with_a_rows_file_is_refused(lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone,
        machine,
        tmp_path,
        together(write_rows(row("n1")), pending_journal()),
        args=lambda work: ["synthesis", "integrate", str(rows_path(work)), "--recover"],
    )
    assert (code, out, err) == (2, "", "mem: give a rows file or --candidates, not both\n")


def test_a_journal_that_is_not_json_is_refused(rig):
    said = "journal.json is not a readable recovery journal"
    integrates(rig, pending_journal("not json"), 2, said, recover_call("--recover"))


def digests(*, drop: str = "", **changes: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        found = {
            name: hashlib.sha256((store_of(work) / rel).read_bytes()).hexdigest()[:10]
            for name, rel in (("n1", "knowledge/queue/n1.md"), ("n2", "knowledge/queue/n2.md"))
        } | changes
        found.pop(drop, None)
        (work / "home" / "expected.json").write_text(json.dumps(found), encoding="utf-8")

    return setup


def expect_notes_args(work: Path) -> list[str]:
    """The call with the digests file of the copy `work` (a paths-by-copy argument, so pass the function)."""
    expected = str(work / "home" / "expected.json")
    return args_for(work, "--group", GROUP, "--expect-notes", expected)


CHANGED = "mem: note changed or missing expected digest: n2\n"


@pytest.mark.parametrize(
    "case",
    [
        ("ok", digests(), ""),
        ("mismatch", digests(n2="0" * 10), CHANGED),
        ("not-hex", digests(n2="XYZ"), CHANGED),
        ("not-ten", digests(n2="0" * 11), CHANGED),
        ("empty", digests(n2=""), CHANGED),
        ("no-key", digests(drop="n2"), CHANGED),
    ],
    ids=lambda case: case[0],
)
def test_expected_note_digests(case, lone, machine, tmp_path):
    setup = together(write_rows(row("n1"), row("n2")), case[1])
    (code, _, err), _ = run_one(lone, machine, tmp_path, setup, args=expect_notes_args)
    assert (code, err) == ((2, case[2]) if case[2] else (0, ""))


def test_expected_notes_that_are_no_object_are_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "expected.json").write_text("[]", encoding="utf-8")

    (code, _, err), _ = run_one(
        lone,
        machine,
        tmp_path,
        together(write_rows(row("n1")), setup),
        args=expect_notes_args,
    )
    assert (code, err) == (2, "mem: expected notes must be a JSON object\n")


@pytest.fixture
def rig(lone, beside, machine, tmp_path):
    return lone, beside, machine, tmp_path


def defers(rig, setup, extra=(), args=None):
    """Python answers: the binary leaves the machine as it was and names the missing launcher."""
    lone, beside, machine, tmp_path = rig
    run_one(beside, machine, tmp_path / "beside", setup, extra, args=args)
    work = reset(machine, tmp_path / "lone")
    setup(work)
    before = snapshot(work)
    call = Call(args(work) if args is not None else args_for(work, *extra))
    [(code, _, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert handed_over(call.args, code, err), (code, err)


def integrates(rig, setup, code: int, said: str, args=None) -> None:
    """The binary alone answers an `integrate` of the rows file."""
    lone, _, machine, tmp_path = rig
    words = args or (lambda work: args_for(work, "--group", GROUP))
    call = Call(words(tmp_path / "answered"))
    answered(lone, machine, tmp_path, call, setup, code, said)


def raw_crlf(rel: str = "knowledge/queue/n3.md") -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = store_of(work) / rel
        path.write_bytes(path.read_bytes().replace(b"\n", b"\r\n"))

    return setup


def link_journal(work: Path) -> None:
    target = work / "home" / "elsewhere"
    (store_of(work) / JOURNAL).symlink_to(target, target_is_directory=True)


ORPHAN = "[n9](../knowledge/queue/n9.md) Orphan first.\n\nSources: [n9](../knowledge/queue/n9.md)"
ESCAPED = "Fact.[n9](../knowledge/queue/n%39.md)\n\nSources: [n9](../knowledge/queue/n9.md)"
NATIVE_ON_CODE_AND_ACCENTS = {
    "unit-row-on-a-non-ascii-part": together(
        write_rows(unit_row("n1", 1, "plain", "Caf\u00e9 fact.\n\nSources: experience 2026-11-30")),
        store_file(
            "syntheses/queues.md",
            QUEUES.replace(PLAIN, "Caf\u00e9 fact.\n\nSources: experience 2026-11-30"),
        ),
    ),
    "unit-row-on-a-part-validate-section-refuses": together(
        write_rows(unit_row("n1", 1, "plain", ORPHAN)),
        store_file("syntheses/queues.md", QUEUES.replace(PLAIN, ORPHAN)),
    ),
    "unit-row-on-a-part-with-an-escaped-link": together(
        write_rows(unit_row("n1", 1, "plain", ESCAPED)),
        store_file("syntheses/queues.md", QUEUES.replace(PLAIN, ESCAPED)),
    ),
    "non-ascii-claim": together(
        write_rows(row("n1")), store_file("knowledge/queue/n1.md", note("\u00d1and\u00fa runs."))
    ),
}


@pytest.mark.parametrize("name", list(NATIVE_ON_CODE_AND_ACCENTS))
def test_a_part_or_claim_with_accents_or_escapes_is_integrated_as_python_integrates_it(
    name, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, NATIVE_ON_CODE_AND_ACCENTS[name], ["--group", GROUP])


DEFERRED = {
    "crlf-member-of-the-changed-part": together(
        write_rows(row("n1")), raw_crlf("knowledge/queue/joined.md")
    ),
    "claim-with-code": together(
        write_rows(row("n1")), store_file("knowledge/queue/n1.md", note("`code` runs."))
    ),
    "rows-file-missing": lambda work: None,
    "rows-file-not-utf8": write_rows(raw=b"\xff\xfe"),
}


def broken_json(work: Path) -> None:
    (work / "home" / "expected.json").write_text("{not json", encoding="utf-8")


def link_target(rel: str) -> Callable[[Path], None]:
    """`rel` of the store as a symlink to a file elsewhere: Python raises at write time, so it answers the call."""

    def setup(work: Path) -> None:
        elsewhere = work / "home" / "elsewhere.txt"
        elsewhere.write_text("x\n", encoding="utf-8", newline="\n")
        (store_of(work) / rel).unlink(missing_ok=True)
        (store_of(work) / rel).symlink_to(elsewhere)

    return setup


@pytest.mark.parametrize("rel", ["knowledge/queue/n3.md", "knowledge/queue/m2.md"])
def test_a_crlf_note_that_is_no_member_of_a_changed_part_is_read_natively(
    rel, lone, machine, tmp_path
):
    (code, out, err), _ = run_one(
        lone,
        machine,
        tmp_path,
        together(write_rows(row("n1", "plain")), raw_crlf(rel)),
        ["--group", GROUP],
    )
    assert (code, err) == (0, "") and f"group\t{GROUP}" in out.splitlines()


def test_a_part_of_a_crlf_synthesis_is_refused_as_python_refuses_it(lone, machine, tmp_path):
    setup = together(write_rows(row("n1")), raw_crlf("syntheses/queues.md"))
    (code, out, _), _ = run_one(lone, machine, tmp_path, setup, ["--group", GROUP])
    assert code == 0 and "queues.md has CRLF line ends" in out


ANSWERED = {
    "claim-with-code": (0, "cannot be read"),
    "crlf-member-of-the-changed-part": (
        0,
        "applied",
        {
            "home/store/syntheses/queues.md": "Rust moves values by default.",
            "home/store/knowledge/queue/n1.md": "queues#plain",
        },
    ),
    "rows-file-missing": (2, "rows.txt"),
    "rows-file-not-utf8": (2, "is not valid UTF-8"),
}


@pytest.mark.parametrize("name", list(DEFERRED))
def test_what_the_binary_leaves_to_python(name, rig):
    if name in ANSWERED:
        lone, _, machine, tmp_path = rig
        call = Call(args_for(tmp_path / "answered", "--group", GROUP))
        answered(lone, machine, tmp_path, call, DEFERRED[name], *ANSWERED[name])
        return
    defers(rig, DEFERRED[name], ["--group", GROUP])


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks")
def test_a_symlinked_log_is_refused(rig):
    integrates(
        rig, together(write_rows(row("n1")), link_target(LOG)), 2, "the curation log is a link"
    )


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks")
def test_a_symlinked_synthesis_is_refused(rig):
    def link_synthesis(work: Path) -> None:
        path = store_of(work) / "syntheses" / "queues.md"
        target = work / "home" / "queues-real.md"
        target.write_bytes(path.read_bytes())
        path.unlink()
        path.symlink_to(target)

    integrates(rig, together(write_rows(row("n1")), link_synthesis), 2, "queues.md is a symlink")


def test_a_repeated_expect_notes_option_reads_the_last_file_as_python_does(lone, machine, tmp_path):
    run_one(
        lone,
        machine,
        tmp_path,
        write_rows(row("n1")),
        ["--group", GROUP, "--expect-notes", "x", "--expect-notes", "y"],
    )


def test_expected_notes_with_a_json_syntax_error_are_refused_as_python_refuses_them(
    lone, machine, tmp_path
):
    setup = together(write_rows(row("n1")), broken_json)
    integrates(
        (lone, None, machine, tmp_path),
        setup,
        2,
        "expected.json is not valid JSON",
        expect_notes_args,
    )


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks")
def test_a_symlinked_journal_is_refused(rig):
    integrates(
        rig, together(write_rows(row("n1")), link_journal), 2, ".integrate-recovery is a symlink"
    )


@pytest.mark.parametrize(
    "extra", [["--group=" + GROUP], ["--grou", GROUP]], ids=["equals-form", "abbreviation"]
)
def test_the_group_option_in_another_spelling_is_read_natively(extra, lone, machine, tmp_path):
    (code, out, err), _ = run_one(lone, machine, tmp_path, write_rows(row("n1")), extra)
    assert (code, err) == (0, "")
    assert f"group\t{GROUP}" in out.splitlines()


@pytest.mark.parametrize(
    "extra",
    [
        ["--help"],
        ["--group"],
    ],
    ids=lambda extra: extra[0],
)
def test_other_forms_of_the_command_are_left_to_python(extra, rig):
    defers(rig, write_rows(row("n1")), extra)


@pytest.mark.parametrize(
    "words",
    [
        ["--group", GROUP],
        ["--expect-notes", "x.json"],
        [],
        ["--candidates", "--group", GROUP],
        ["--group", GROUP, "--candidates"],
    ],
    ids=" ".join,
)
def test_a_group_or_expected_notes_without_a_file_is_refused_natively(
    words, lone, machine, tmp_path
):
    (code, out, err), _ = run_one(
        lone,
        machine,
        tmp_path,
        write_rows(row("n1")),
        args=lambda _: ["synthesis", "integrate", *words],
    )
    assert (code, out, err) == (2, "", "mem: give a rows file or --candidates, not both\n")


def test_a_group_before_the_file_is_read_natively(lone, machine, tmp_path):
    (code, out, err), _ = run_one(
        lone,
        machine,
        tmp_path,
        write_rows(row("n1")),
        args=lambda work: ["synthesis", "integrate", "--group", GROUP, str(rows_path(work))],
    )
    assert (code, err) == (0, "") and f"group\t{GROUP}" in out.splitlines()


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX modes")
@pytest.mark.skipif(running_as_root(), reason="root writes a file whatever its mode")
def test_a_file_that_cannot_be_written_is_refused_and_nothing_is_written(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (store_of(work) / "syntheses" / "queues.md").chmod(0o444)

    (code, _, err), _ = run_one(
        lone, machine, tmp_path, together(write_rows(row("n1")), read_only), ["--group", GROUP]
    )
    assert (code, err) == (2, "mem: not writable: queues.md\n")
