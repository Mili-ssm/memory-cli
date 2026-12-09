"""Differential test of the native `mem synthesis integrate FILE` for `append` rows against the Python launcher (Task 14, P6a2).

One machine is built once: a store with syntheses whose parts take notes (one of them already has a member note with
a stamp), knowledge notes in every state a row can meet, and a project. Each case resets a copy, runs the command
through `mem-py`, resets again and runs the Rust binary; exit code, stdout, stderr and every file and folder under
the machine (the journal folder with its lock file included) are compared; `.curation-log` with its stamps masked.
Cases without `--group` mask the random group in the output and in the log (the only difference allowed). The native
cases run a binary with no `mem-py` beside it, so a deferral fails; the deferral cases show that the binary writes
nothing before it hands the call to Python (`unit N` rows, `--recover`, odd argument forms, a store this port reads
differently).
"""

from __future__ import annotations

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
QUEUES = synthesis(
    ("Basics", PART), ("Plain", PLAIN), ("Listed", LISTED), ("Other", PLAIN), ("Mixed", MIXED)
)
NOTES = {
    EXISTING_REL: member(),
    "knowledge/queue/n1.md": note("Rust moves values by default."),
    "knowledge/queue/n2.md": note("Borrowing lends a value."),
    "knowledge/queue/n3.md": note("Queues are fair."),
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
    files = {"syntheses/queues.md": QUEUES, "syntheses/dups.md": dups, **NOTES}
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


def run_one(lone, machine, tmp_path, setup, extra=(), *, busy=False, args=None):  # ruff: ignore[too-many-arguments]
    """Both implementations on a copy each; every result and the whole machine afterwards must be equal."""
    group = "--group" not in extra
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        setup(work)
        call = Call(args if args is not None else args_for(work, *extra))
        with held(work, busy):
            results = execute(command, machine, work, [call])
        results = [(c, unrandom(o, group=group), unrandom(e, group=group)) for c, o, e in results]
        outcomes.append((results, usage_lines(masked(snapshot(work), group=group))))
    python, rust = outcomes
    assert rust[0] == python[0]
    assert rust[1] == python[1]
    return rust[0][0], rust[1]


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


REFUSED = {
    "no such note": row("nobody"),
    "ambiguous note": row("dup"),
    "not a knowledge note": row("paper"),
    "a note that is no mapping": row("mapless"),
    "already part": row("joined"),
    "the member": row("existing-note"),
    "superseded": row("superseded"),
    "disputed": row("disputed"),
    "no synthesis": row("n1", "plain", synthesis_name="nothing"),
    "no section": row("n1", "nothing"),
    "summary": row("n1", "summary", "What it says."),
    "repeated heading": row("n1", "same", synthesis_name="dups"),
    "part changed": f"n1 | s:queues#plain | append | {'0' * 10}",
    "claim empty": row("empty"),
    "secret": row("secret"),
    "colon": row("colon"),
    "brackets": row("brackets"),
    "two sentences": row("two"),
    "forbidden term": row("banned"),
}


@pytest.mark.parametrize("name", list(REFUSED))
def test_each_refusal_kind(name, lone, machine, tmp_path):
    setup = together(write_rows(REFUSED[name]), terms("zzbanned\n"))
    (code, out, err), _ = run_one(lone, machine, tmp_path, setup, ["--group", GROUP])
    assert (code, err) == (0, "") and "refused" in out and "applied" not in out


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
    assert (code, out, err) == ((2, "", err) if case[0] == "lines" else (0, "no rows\n", ""))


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


def test_a_pending_journal_is_refused(lone, machine, tmp_path):
    setup = together(write_rows(row("n1")), store_file(f"{JOURNAL}/journal.json", "{}"))
    (code, _, err), _ = run_one(lone, machine, tmp_path, setup, ["--group", GROUP])
    assert (code, err) == (2, "mem: integration recovery is pending\n")


def test_a_busy_lock_changes_nothing(lone, machine, tmp_path):
    (code, _, err), _ = run_one(
        lone, machine, tmp_path, write_rows(row("n1")), ["--group", GROUP], busy=True
    )
    assert (code, err) == (2, "mem: another file operation or recovery is running\n")


def digests(**changes: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        found = {
            name: hashlib.sha256((store_of(work) / rel).read_bytes()).hexdigest()[:10]
            for name, rel in (("n1", "knowledge/queue/n1.md"), ("n2", "knowledge/queue/n2.md"))
        } | changes
        (work / "home" / "expected.json").write_text(json.dumps(found), encoding="utf-8")

    return setup


@pytest.mark.parametrize(
    "case",
    [
        ("ok", digests(), 0),
        ("mismatch", digests(n2="0" * 10), 2),
        ("not-hex", digests(n2="XYZ"), 2),
        ("missing", digests(n2=""), 2),
    ],
    ids=lambda case: case[0],
)
def test_expected_note_digests(case, lone, machine, tmp_path):
    setup = together(write_rows(row("n1"), row("n2")), case[1])
    work = tmp_path / "m"
    args = args_for(work, "--group", GROUP, "--expect-notes", str(work / "home" / "expected.json"))
    (code, _, _), _ = run_one(lone, machine, tmp_path, setup, args=args)
    assert code == case[2]


def test_expected_notes_that_are_no_object_are_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (work / "home" / "expected.json").write_text("[]", encoding="utf-8")

    args = args_for(
        tmp_path / "m",
        "--group",
        GROUP,
        "--expect-notes",
        str(tmp_path / "m" / "home" / "expected.json"),
    )
    (code, _, err), _ = run_one(
        lone, machine, tmp_path, together(write_rows(row("n1")), setup), args=args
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
    call = Call(args if args is not None else args_for(work, *extra))
    [(code, _, err)] = execute(lone, machine, work, [call])
    assert snapshot(work) == before, "the binary wrote before it deferred"
    assert "mem-py" in err and code != 0, (code, err)


def raw_crlf(work: Path) -> None:
    path = store_of(work) / "knowledge/queue/n3.md"
    path.write_bytes(path.read_bytes().replace(b"\n", b"\r\n"))


def link_journal(work: Path) -> None:
    target = work / "home" / "elsewhere"
    (store_of(work) / JOURNAL).symlink_to(target, target_is_directory=True)


DEFERRED = {
    "unit-row": write_rows(f"n1 | s:queues#plain | unit 1 | {fp(PLAIN)}"),
    "non-ascii-claim": together(
        write_rows(row("n1")), store_file("knowledge/queue/n1.md", note("Ñandú runs."))
    ),
    "crlf-note-elsewhere": together(write_rows(row("n1")), raw_crlf),
    "rows-file-missing": lambda work: None,
    "rows-file-not-utf8": write_rows(raw=b"\xff\xfe"),
    "claim-with-code": together(
        write_rows(row("n1")), store_file("knowledge/queue/n1.md", note("`code` runs."))
    ),
    "synthesis-with-a-heading-accent": together(
        write_rows(row("n1")), store_file("syntheses/queues.md", QUEUES + "## Résumé\n\nText.\n")
    ),
}


@pytest.mark.parametrize("name", list(DEFERRED))
def test_what_the_binary_leaves_to_python(name, rig):
    defers(rig, DEFERRED[name], ["--group", GROUP])


@pytest.mark.skipif(sys.platform == "win32", reason="symlinks")
def test_a_symlinked_journal_is_left_to_python(rig):
    defers(rig, together(write_rows(row("n1")), link_journal), ["--group", GROUP])


@pytest.mark.parametrize(
    "extra",
    [
        ["--recover"],
        ["--group=" + GROUP],
        ["--grou", GROUP],
        ["--help"],
        ["--group"],
        ["--expect-notes", "x", "--expect-notes", "y"],
    ],
    ids=lambda extra: extra[0],
)
def test_other_forms_of_the_command_are_left_to_python(extra, rig):
    defers(rig, write_rows(row("n1")), extra)


def test_a_group_without_a_file_is_left_to_python(rig):
    defers(rig, write_rows(row("n1")), args=["synthesis", "integrate", "--group", GROUP])


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX modes")
def test_a_file_that_cannot_be_written_is_refused_and_nothing_is_written(lone, machine, tmp_path):
    def read_only(work: Path) -> None:
        (store_of(work) / "syntheses" / "queues.md").chmod(0o444)

    (code, _, err), _ = run_one(
        lone, machine, tmp_path, together(write_rows(row("n1")), read_only), ["--group", GROUP]
    )
    assert (code, err) == (2, "mem: not writable: queues.md\n")
