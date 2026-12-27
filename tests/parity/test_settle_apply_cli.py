"""Differential test of the native `mem settle apply --verdicts F` against the Python launcher (Task 14 P5.1, P5.2).

One machine is built once: a store with four pairs and the state `settle pending` (Python) leaves after its first
look. Each case seeds a fresh copy, writes a verdicts file, runs the command through `mem-py`, resets the copy and
runs the Rust binary. Compared: exit code, stdout, stderr and every file and folder (records in their canonical
form; `.curation-log` with its stamps and the state's `last_apply` masked). The native cases run a binary with no
`mem-py` beside it, so a deferral fails; a refusal leaves the machine as it was.
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import subprocess
import sys
from typing import TYPE_CHECKING, Any

import pytest
from memory_cli.core.platform import locks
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

STATE = ".settle-state.json"
LOCK = ".settle-lock"
LOG = ".settle-log"
CURATION = ".curation-log"
FOLDER = "home/store/memories/"


def record(claim: str, created: str) -> str:
    lines = ["---", "kind: lesson", f"claim: {claim}", f"created: {created}", "observed: 2"]
    return "\n".join([*lines, "status: active", "---", "Body.\n"])


RECORDS = {
    "judged-m": record("Cache the build output between runs", "2026-11-01"),
    "new-m": record("Cache the build output between runs always", "2026-11-02"),
    "judged-n": record("Pin the toolchain version in CI", "2026-11-01"),
    "new-n": record("Pin the toolchain version in CI builds", "2026-11-03"),
    "judged-f": record("Use 3 retries for the upload step", "2026-11-01"),
    "new-f": record("Use 5 retries for the upload step", "2026-11-04"),
    "same-a": record("Review the release notes before tagging", "2026-11-05"),
    "same-b": record("Review the release notes before tagging again", "2026-11-05"),
}


def build(root: Path) -> Machine:
    """The machine after Python's first `settle pending`: four pairs offered once."""
    machine = Machine(root)
    machine.env = pinned_env(machine)
    init_project(machine)
    folder = machine.store / "memories"
    folder.mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    for name, text in RECORDS.items():
        (folder / f"{name}.md").write_bytes(text.encode("utf-8"))
    judged = [name for name in RECORDS if name.startswith("judged")]
    state = json.dumps({"judged": judged, "last_apply": None, "acked": 0, "offered": None})
    (folder / STATE).write_text(state, encoding="utf-8", newline="\n")
    [(code, out, _)] = execute([str(LAUNCHER)], machine, root, [Call(["settle", "pending"])])
    assert code == 0 and out.count("pair ") == 4, out
    return machine


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    return build(tmp_path_factory.mktemp("settle-apply-cli"))


def memories(work: Path) -> Path:
    return work / "home" / "store" / "memories"


def verdicts_path(work: Path) -> Path:
    return work / "home" / "verdicts.json"


def row(a: str, b: str, decision: str = "merge", reason: str = "same lesson") -> dict[str, str]:
    return {"a": a, "b": b, "decision": decision, "reason": reason}


MERGE_M = row("judged-m", "new-m")
NOTHING_N = row("judged-n", "new-n", "nothing", "")


def verdicts(rows: Any) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        text = rows if isinstance(rows, str) else json.dumps(rows)
        verdicts_path(work).write_text(text, encoding="utf-8", newline="\n")

    return setup


def together(*steps: Callable[[Path], None]) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for step in steps:
            step(work)

    return setup


def edit_state(**changes: Any) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = memories(work) / STATE
        state = json.loads(path.read_text(encoding="utf-8")) | changes
        path.write_text(json.dumps(state), encoding="utf-8", newline="\n")

    return setup


def python_pending(machine: Machine) -> Callable[[Path], None]:
    """A second look at the queue by Python: every pair is offered twice."""

    def setup(work: Path) -> None:
        [(code, _, _)] = execute([str(LAUNCHER)], machine, work, [Call(["settle", "pending"])])
        assert code == 0

    return setup


FLOAT_REPR = re.compile(rb"-?\d+\.\d+(e[+-]\d+)?|-?\d+e[+-]\d+")


def _mask_last_apply(found: re.Match[bytes]) -> bytes:
    """The end of the run is a clock reading: masked only when it has the shape of a Python float's repr, so a
    side that wrote anything else (null, an integer, a Rust-style `1e9`) keeps its text and differs."""
    return b'"last_apply": T' if FLOAT_REPR.fullmatch(found[1]) else found[0]


def unrandom(text: str) -> str:
    """The random part of a temporary file's name in an error text."""
    return re.sub(r"\.[A-Za-z0-9_]+\.tmp'", ".R.tmp'", text)


def masked(files: dict[str, Any]) -> dict[str, Any]:
    out = dict(files)
    for name, data in files.items():
        if name.endswith(STATE) and isinstance(data, bytes):
            out[name] = re.sub(rb'"last_apply": ([^,}]+)', _mask_last_apply, data)
        if name.endswith(CURATION) and isinstance(data, bytes):
            out[name] = re.sub(rb'("t": ")[^"]*"', rb'\1T"', data)
    return out


@contextlib.contextmanager
def held(work: Path, taken: bool) -> Generator[None, None, None]:
    """The settle lock of the copy held by this process while the command runs."""
    if not taken:
        yield
        return
    fd = locks.open_lock(memories(work) / LOCK)
    locks.try_lock(fd)
    try:
        yield
    finally:
        locks.release(fd)


def apply_args(work: Path, name: str = "verdicts.json") -> list[str]:
    return ["settle", "apply", "--verdicts", str(work / "home" / name)]


def run_one(lone, machine, tmp_path, setup=None, args=None, **options):
    """Both implementations on a copy each; every result and the whole machine afterwards must be equal."""
    busy = options.pop("busy", False)
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        if setup is not None:
            setup(work)
        with held(work, busy):
            results = execute(command, machine, work, [Call(args or apply_args(work), **options)])
        results = [(code, unrandom(out), unrandom(err)) for code, out, err in results]
        outcomes.append((results, masked(snapshot(work))))
    python, rust = outcomes
    assert rust[0] == python[0]
    assert rust[1] == python[1]
    return rust[0][0], rust[1]


def test_a_merge_is_applied_and_logged(lone, machine, tmp_path):
    (code, out, err), files = run_one(lone, machine, tmp_path, verdicts([MERGE_M]))
    assert (code, err) == (0, "") and out.startswith("applied\trow 1\tsettling 1: m:new-m")
    log = files[FOLDER + LOG].decode()
    assert '"decision": "merge"' in log and '"older": "judged-m"' in log
    assert b'"offered_pairs": null' in files[FOLDER + STATE]


def from_session(*names: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        for name in names:
            path = memories(work) / f"{name}.md"
            text = path.read_text(encoding="utf-8").replace(
                "kind: lesson\n",
                f"kind: lesson\norigin: transcript\nowner_confirmed: 2026-11-03\nsources:\n- session {name}\n",
            )
            path.write_text(text, encoding="utf-8", newline="\n")

    return setup


@pytest.mark.parametrize("names", [["new-m"], ["judged-m"], ["new-m", "judged-m"]])
def test_a_merge_of_records_from_sessions_is_written_as_python_writes_it(
    names, lone, machine, tmp_path
):
    setup = together(from_session(*names), verdicts([MERGE_M]))
    (code, out, _), _ = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and out.startswith("applied\trow 1\t"), out


def test_nothing_leaves_the_pair_and_judges_it(lone, machine, tmp_path):
    (code, out, _), files = run_one(lone, machine, tmp_path, verdicts([NOTHING_N]))
    assert code == 0 and out == "applied\trow 1\tnothing: m:judged-n and m:new-n left as they are\n"
    assert FOLDER + LOG not in files


def test_every_row_of_a_file_is_judged_in_turn(lone, machine, tmp_path):
    rows = [
        MERGE_M,
        NOTHING_N,
        row("  m:judged-f ", "new-f", "merge", "  fewer\tretries "),
        row("same-a", "same-b", "merge", "same"),
        row("same-a", "same-b", "nothing", ""),
    ]
    (code, out, _), _ = run_one(lone, machine, tmp_path, verdicts(rows))
    assert code == 0 and len(out.splitlines()) == 5, out
    assert "the claims differ in 3, 5" in out and "cannot tell which is newer" in out


REFUSALS = {
    name: (rows, fragment)
    for name, rows, fragment in [
        ("unknown-decision", [row("judged-m", "new-m", "maybe")], "decision must be one of"),
        ("not-a-pair", [row("judged-m", "judged-n")], "not a pair waiting"),
        ("same-handle", [row("judged-m", "judged-m")], "not a pair waiting"),
        ("no-such-handle", [row("judged-m", "ghost")], "not a pair waiting"),
        ("no-reason", [row("judged-m", "new-m", "merge", "  ")], "a reason is needed"),
        ("touched", [MERGE_M, row("new-m", "judged-m", "nothing", "")], "already changed"),
        ("flagged", [row("judged-f", "new-f")], "may be opposites"),
        ("undecidable", [row("same-a", "same-b")], "cannot tell which is newer"),
        ("not-an-object", [1, "x", None, [], [MERGE_M]], "a row needs a, b, decision and reason"),
        ("missing-key", [{"a": "judged-m", "b": "new-m", "decision": "merge"}], "a row needs"),
        ("number-reason", [{**MERGE_M, "reason": 3}], "a row needs"),
        ("extra-keys", [{**MERGE_M, "extra": [1.5, {"x": None}]}], "applied"),
        ("empty", [], ""),
        ("not-a-list", {"a": 1}, "must hold a list"),
        ("a-number", 3, "must hold a list"),
        ("unicode-reason", [{**MERGE_M, "reason": "é\x0bünï"}], "applied"),
    ]
}


@pytest.mark.parametrize("name", list(REFUSALS))
def test_each_refusal_kind(name, lone, machine, tmp_path):
    rows, fragment = REFUSALS[name]
    (code, out, err), _ = run_one(lone, machine, tmp_path, verdicts(rows))
    assert (code, err) == (0, "") and fragment in out


def test_a_pair_offered_twice_without_a_decision_is_left(lone, machine, tmp_path):
    setup = together(python_pending(machine), verdicts([MERGE_M]))
    (code, out, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and out.count("applied") == 1
    log = files[FOLDER + LOG].decode().splitlines()
    assert len(log) == 4 and all('"decision": "left"' in line for line in log[1:])


def text_changed(change: Callable[[str], str]) -> Callable[[Path], None]:
    """The state text changed as written, for spellings `json.dumps` of a Python dict cannot give."""

    def setup(work: Path) -> None:
        path = memories(work) / STATE
        path.write_text(change(path.read_text(encoding="utf-8")), encoding="utf-8", newline="\n")

    return setup


def appended(tail: str) -> Callable[[Path], None]:
    return text_changed(lambda text: text[:-1] + ", " + tail + "}")


def counts(new: str) -> Callable[[Path], None]:
    """Every offer count of the state spelled `new`."""

    def spell(text: str) -> str:
        offers = re.search(r'"offers": \{[^}]*\}', text)
        assert offers
        return text.replace(offers[0], re.sub(r": \d+", f": {new}", offers[0]))

    return text_changed(spell)


# a state Python reads and writes back in its own spelling: the run keeps every key and writes the end of the run
ODD_STATE_STEPS = {
    "nan-and-infinities": appended('"n": NaN, "i": -Infinity, "j": 1e400'),
    "booleans": appended('"b": true, "c": [false, null]'),
    "repeated-key": appended('"x": 1, "y": 3, "x": 2'),
    "past-64-bits": appended('"h": 18446744073709551615, "g": -9223372036854775809'),
    "float-spellings": appended('"f": 1e2, "z": -0.0, "w": [1E-7, 0.1e1]'),
    "negative-zero": appended('"acked_too": -0'),
    "boolean-offer-counts": counts("true"),
    "huge-offer-counts": counts(str(2**100)),
}


@pytest.mark.parametrize("name", list(ODD_STATE_STEPS))
@pytest.mark.parametrize("twice", [False, True], ids=["offered-once", "offered-twice"])
def test_a_state_in_pythons_own_spelling_is_changed_and_written_back_as_python_does(
    name, twice, lone, machine, tmp_path
):
    steps = [python_pending(machine)] if twice else []
    setup = together(*steps, ODD_STATE_STEPS[name], verdicts([MERGE_M, NOTHING_N]))
    (code, _, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0
    assert files[FOLDER + STATE].startswith(b'{"judged": [')


def test_a_pair_offered_once_stays_pending(lone, machine, tmp_path):
    (code, _, _), files = run_one(lone, machine, tmp_path, verdicts([MERGE_M]))
    state = json.loads(files[FOLDER + STATE].replace(b'"last_apply": T', b'"last_apply": 0'))
    assert code == 0 and state["offers"] and FOLDER + LOG in files


def test_a_log_that_already_has_settlings_continues_its_numbers(lone, machine, tmp_path):
    def seed(work: Path) -> None:
        line = json.dumps({"seq": 7, "date": "2026-12-01", "decision": "merge", "files": {}})
        (memories(work) / LOG).write_text(line + "\n", encoding="utf-8", newline="\n")

    (code, out, _), _ = run_one(lone, machine, tmp_path, together(seed, verdicts([MERGE_M])))
    assert code == 0 and "settling 8:" in out


def test_without_a_listing_every_row_is_refused(lone, machine, tmp_path):
    setup = together(edit_state(offered_pairs=None), verdicts([MERGE_M, NOTHING_N]))
    (code, out, err), files = run_one(lone, machine, tmp_path, setup)
    assert code == 1 and out.count("no listing is recorded") == 2
    assert err == "mem: run `mem settle pending` first: nothing was changed\n"
    assert FOLDER + LOG not in files


def test_without_a_listing_and_without_rows_one_line_is_refused(lone, machine, tmp_path):
    setup = together(edit_state(offered_pairs=None), verdicts([]))
    (code, out, _), _ = run_one(lone, machine, tmp_path, setup)
    assert code == 1 and out.startswith("refused\tno listing is recorded")


def test_a_missing_verdicts_file_is_refused(lone, machine, tmp_path):
    (code, out, err), files = run_one(lone, machine, tmp_path)
    assert (code, out) == (2, "")
    assert err.startswith("mem: cannot read the verdicts: [Errno 2] No such file or directory")
    assert FOLDER + LOG not in files


def test_a_busy_settle_lock_changes_nothing(lone, machine, tmp_path):
    (code, out, err), files = run_one(lone, machine, tmp_path, verdicts([MERGE_M]), busy=True)
    assert (code, out) == (2, "")
    assert (
        err == "mem: another mem settle command is running: nothing was changed, try again later\n"
    )
    assert FOLDER + LOG not in files


@contextlib.contextmanager
def write_lock_held(lone, machine, work: Path) -> Generator[None, None, None]:
    """The store write lock of the copy held by a binary process, as the other write-lock parity tests do."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("MEM_")}
    env |= {k: v.replace(str(machine.root), str(work)) for k, v in machine.env.items()}
    hold = subprocess.Popen(
        [*lone, "__hold-write-lock"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=env,
    )
    assert hold.stdout is not None and hold.stdin is not None
    assert hold.stdout.readline().strip() == "held"
    try:
        yield
    finally:
        hold.stdin.write("\n")
        hold.stdin.flush()
        hold.wait(timeout=30)


def test_a_busy_write_lock_changes_nothing(lone, machine, tmp_path):
    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        verdicts([MERGE_M])(work)
        with write_lock_held(lone, machine, work):
            before = masked(snapshot(work))  # with the holder's own state folder
            results = execute(command, machine, work, [Call(apply_args(work))])
        after = masked(snapshot(work))
        new = set(after) - set(before)
        assert new <= {FOLDER + LOCK}, new  # only the settle lock file, which Python takes too
        assert {k: v for k, v in after.items() if k in before} == before
        outcomes.append((results, after))
    python, rust = outcomes
    assert rust == python
    [(code, out, err)] = rust[0]
    assert (code, out) == (6, "") and "another mem command is writing memories" in err


def test_a_read_only_store_is_refused(lone, machine, tmp_path):
    setup = together(
        lambda work: (work / "home" / "store" / "mem-store.yaml").unlink(), verdicts([MERGE_M])
    )
    env = {"MEM_MEMORIES": str(machine.store / "memories")}
    (code, out, err), _ = run_one(lone, machine, tmp_path, setup, env=env)
    assert (code, out) == (2, "") and err.startswith("mem: the memories folder is inside the store")


def test_a_missing_memories_folder_is_refused(lone, machine, tmp_path):
    nowhere = str(machine.root / "home" / "nowhere")
    result, files = run_one(
        lone, machine, tmp_path, verdicts([MERGE_M]), env={"MEM_MEMORIES": nowhere}
    )
    assert result == (2, "", "mem: there is no global memories folder.\n")
    assert "home/nowhere/" not in files


def test_the_root_option_before_the_command_is_native(lone, machine, tmp_path):
    def args(work: Path) -> list[str]:
        return ["--root", "../store", *apply_args(work)]

    outcomes = []
    for command in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        verdicts([MERGE_M])(work)
        outcomes.append(execute(command, machine, work, [Call(args(work))]))
    assert outcomes[0] == outcomes[1] and outcomes[0][0][0] == 0


def test_a_merge_that_cannot_log_is_refused_with_its_failure(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (memories(work) / CURATION).mkdir()
        verdicts([MERGE_M, NOTHING_N])(work)

    (code, out, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and out.startswith(f"refused\trow 1\t{FOLDER_REFUSAL}")
    assert FOLDER + LOG not in files


# Opening a folder to append is EISDIR on POSIX, EACCES on Windows; each case asserts parity with Python first.
FOLDER_REFUSAL = (
    "[Errno 13] Permission denied" if sys.platform == "win32" else "[Errno 21] Is a directory"
)

LONG = (
    "new-m-" + "x" * 244
)  # the file name fits a folder, the temporary file `replace_file` makes beside it does not


def long_named_keep(work: Path) -> None:
    """The kept record of MERGE_M has a name so long that the temporary file beside it cannot be made: the dropped
    record is written, then the kept one fails (an `OSError`, which Python turns into a `failed` row with
    `"partial": true`)."""
    folder = memories(work)
    (folder / "new-m.md").rename(folder / f"{LONG}.md")
    state = (folder / STATE).read_text(encoding="utf-8").replace('"new-m"', f'"{LONG}"')
    (folder / STATE).write_text(state, encoding="utf-8", newline="\n")


@pytest.mark.skipif(
    sys.platform == "win32", reason="a 250-character file name passes MAX_PATH only with long paths"
)
def test_a_merge_that_fails_after_one_write_is_failed_and_partial(lone, machine, tmp_path):
    rows = [row("judged-m", LONG), NOTHING_N]
    (code, out, err), files = run_one(
        lone, machine, tmp_path, together(long_named_keep, verdicts(rows))
    )
    assert (code, err) == (0, "")
    first = out.splitlines()[0]
    # ENAMETOOLONG is 36 on Linux, 63 on macOS: parity with Python is asserted above.
    assert re.match(r"failed\trow 1\t\[Errno \d+\] File name too long", first), out
    assert first.endswith("settling 1: mem settle undo 1 puts them back")
    entry = json.loads(files[FOLDER + LOG].splitlines()[0])
    assert entry["partial"] is True and list(entry["files"]) == ["judged-m"]
    assert "superseded" in str(files[FOLDER + "judged-m.md"])


SUPERSEDE_N = row("judged-n", "new-n", "supersede", "pinned builds replace it")
DISTINCT_F = row("judged-f", "new-f", "distinct", "different counts")
DISTINCT_SAME = row("same-a", "same-b", "distinct", "  two  topics ")


def test_a_supersede_marks_the_older_record_whatever_the_order_of_the_row(lone, machine, tmp_path):
    for first, second in [("judged-n", "new-n"), ("new-n", "judged-n")]:
        rows = [row(first, second, "supersede", "pinned builds replace it")]
        (code, out, err), files = run_one(lone, machine, tmp_path, verdicts(rows))
        assert (code, err) == (0, "")
        assert out == "applied\trow 1\tsettling 1: m:judged-n\tsuperseded by m:new-n\n"
        entry = json.loads(files[FOLDER + LOG].splitlines()[0])
        assert entry["decision"] == "supersede" and list(entry["files"]) == ["judged-n"]
        assert "superseded" in str(files[FOLDER + "judged-n.md"])


def test_a_distinct_row_marks_both_records_even_when_the_order_is_unknown(lone, machine, tmp_path):
    (code, out, _), files = run_one(lone, machine, tmp_path, verdicts([DISTINCT_SAME, DISTINCT_F]))
    assert code == 0 and out.count("applied") == 2, out
    assert "kept apart from m:same-b" in out and "kept apart from m:new-f" in out
    entries = [json.loads(line) for line in files[FOLDER + LOG].splitlines()]
    assert [list(e["files"]) for e in entries] == [["same-b", "same-a"], ["new-f", "judged-f"]]
    assert "distinct_from" in str(files[FOLDER + "new-f.md"])


def test_the_three_actions_in_one_file_are_judged_and_written_in_turn(lone, machine, tmp_path):
    rows = [MERGE_M, SUPERSEDE_N, DISTINCT_F, row("same-a", "same-b", "nothing", "")]
    (code, out, _), files = run_one(lone, machine, tmp_path, verdicts(rows))
    assert code == 0 and out.count("applied") == 4, out
    assert len(files[FOLDER + LOG].splitlines()) == 3


@pytest.mark.parametrize("second", ["merge", "supersede", "distinct", "nothing"])
def test_a_pair_that_an_earlier_supersede_or_distinct_changed_is_refused(
    second, lone, machine, tmp_path
):
    for first in [SUPERSEDE_N, row("judged-n", "new-n", "distinct", "apart")]:
        rows = [first, row("new-n", "judged-n", second, "again")]
        (code, out, _), _ = run_one(lone, machine, tmp_path, verdicts(rows))
        assert code == 0 and "already changed by an earlier row" in out.splitlines()[1]


SPECIFIC_LINES = {
    "supersede-no-reason": (
        row("judged-n", "new-n", "supersede", " "),
        "refused\trow 1\ta reason is needed\n",
    ),
    "distinct-no-reason": (
        row("judged-n", "new-n", "distinct", ""),
        "refused\trow 1\ta reason is needed\n",
    ),
    "supersede-undecidable": (
        row("same-a", "same-b", "supersede", "r"),
        (
            "refused\trow 1\tcannot tell which is newer (same creation date, both or neither judged): "
            "only distinct or nothing are allowed\n"
        ),
    ),
    "supersede-flagged-is-allowed": (
        row("judged-f", "new-f", "supersede", "newer count"),
        "applied\trow 1\tsettling 1: m:judged-f\tsuperseded by m:new-f\n",
    ),
    "distinct-not-a-pair": (
        row("judged-n", "new-f", "distinct", "r"),
        "refused\trow 1\tm:judged-n and m:new-f are not a pair waiting for a decision\n",
    ),
}


@pytest.mark.parametrize("name", list(SPECIFIC_LINES))
def test_the_rules_of_supersede_and_distinct_rows(name, lone, machine, tmp_path):
    """`run_one` proves Rust's line and files equal Python's; the line is pinned here so a flipped rule fails."""
    given, line = SPECIFIC_LINES[name]
    (code, out, err), _ = run_one(lone, machine, tmp_path, verdicts([given]))
    assert (code, err, out) == (0, "", line)


def test_the_settle_log_lines_of_supersede_and_distinct_rows(lone, machine, tmp_path):
    """The lines of `.settle-log` as Python writes them (`run_one` compares the whole file byte for byte, the
    pinned date and the hashes of the records included), read directly."""
    rows = [SUPERSEDE_N, DISTINCT_F]
    (code, _, _), files = run_one(lone, machine, tmp_path, verdicts(rows))
    assert code == 0
    lines = [json.loads(line) for line in files[FOLDER + LOG].decode().splitlines()]
    assert [(e["decision"], list(e["files"]), e["reason"]) for e in lines] == [
        ("supersede", ["judged-n"], "pinned builds replace it"),
        ("distinct", ["new-f", "judged-f"], "different counts"),
    ]
    assert [list(e) for e in lines] == [
        ["seq", "date", "decision", "older", "newer", "reason", "files", "claims"]
    ] * 2
    assert [(e["seq"], e["date"], e["older"], e["newer"]) for e in lines] == [
        (1, "2026-12-06", "judged-n", "new-n"),
        (2, "2026-12-06", "judged-f", "new-f"),
    ]
    assert lines[0]["claims"] == {
        "older": "Pin the toolchain version in CI",
        "newer": "Pin the toolchain version in CI builds",
    }
    assert all(set(e["files"][name]) == {"before", "after"} for e in lines for name in e["files"])


def test_a_supersede_that_cannot_log_is_refused_with_its_failure(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        (memories(work) / CURATION).mkdir()
        verdicts([SUPERSEDE_N, DISTINCT_F])(work)

    (code, out, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and out.startswith(f"refused\trow 1\t{FOLDER_REFUSAL}")
    assert FOLDER + LOG not in files


@pytest.mark.skipif(
    sys.platform == "win32", reason="a 250-character file name passes MAX_PATH only with long paths"
)
def test_a_supersede_whose_write_fails_changes_no_record_and_is_refused(lone, machine, tmp_path):
    def setup(work: Path) -> None:
        folder = memories(work)
        (folder / "judged-n.md").rename(folder / f"{LONG}.md")
        state = (folder / STATE).read_text(encoding="utf-8").replace('"judged-n"', f'"{LONG}"')
        (folder / STATE).write_text(state, encoding="utf-8", newline="\n")
        verdicts([row(LONG, "new-n", "supersede", "r"), NOTHING_N])(work)

    (code, out, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and re.match(r"refused\trow 1\t\[Errno \d+\] File name too long", out), out
    assert FOLDER + LOG not in files


@pytest.mark.skipif(
    sys.platform == "win32", reason="a 250-character file name passes MAX_PATH only with long paths"
)
def test_a_distinct_that_fails_after_one_write_is_failed_and_partial(lone, machine, tmp_path):
    rows = [row("judged-m", LONG, "distinct", "r"), NOTHING_N]
    (code, out, _), files = run_one(
        lone, machine, tmp_path, together(long_named_keep, verdicts(rows))
    )
    first = out.splitlines()[0]
    assert code == 0 and re.match(r"failed\trow 1\t\[Errno \d+\] File name too long", first), out
    entry = json.loads(files[FOLDER + LOG].splitlines()[0])
    assert entry["partial"] is True and list(entry["files"]) == ["judged-m"]


@pytest.mark.parametrize("decision", ["supersede", "distinct"])
def test_a_moved_record_is_not_refused_by_a_settle_row(decision, lone, machine, tmp_path):
    """Unlike `mem supersede` and `mem distinct`, Python's settle path never looks at `moved_to`."""

    def setup(work: Path) -> None:
        path = memories(work) / "judged-n.md"
        text = path.read_text(encoding="utf-8").replace(
            "status: active", "status: active\nmoved_to: ../x/m:judged-n"
        )
        path.write_text(text, encoding="utf-8", newline="\n")
        verdicts([row("judged-n", "new-n", decision, "r")])(work)

    (code, out, err), _ = run_one(lone, machine, tmp_path, setup)
    assert (code, err) == (0, "") and out.startswith("applied\trow 1\t"), out


@pytest.mark.parametrize(
    ("rows", "sessions"),
    [([SUPERSEDE_N], ()), ([DISTINCT_F], ()), ([DISTINCT_SAME], ()), ([MERGE_M], ("new-m",))],
    ids=["supersede", "distinct", "tie", "merge-of-a-session-record"],
)
def test_undo_of_a_native_settling_agrees_in_python_and_rust(
    rows, sessions, lone, machine, tmp_path
):
    """Applied natively; then `settle undo 1` by Python and by the binary on a copy each."""
    outcomes = []
    for undo in ([str(LAUNCHER)], lone):
        work = reset(machine, tmp_path / "m")
        together(from_session(*sessions), verdicts(rows))(work)
        [(code, _, _)] = execute(lone, machine, work, [Call(apply_args(work))])
        assert code == 0
        [(code, out, err)] = execute(undo, machine, work, [Call(["settle", "undo", "1"])])
        outcomes.append(((code, out, err), masked(snapshot(work))))
    assert outcomes[0] == outcomes[1] and outcomes[0][0][0] == 0


@pytest.fixture
def rig(lone, machine, tmp_path):
    return lone, machine, tmp_path


def raw_bytes(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        verdicts_path(work).write_bytes(data)

    return setup


def with_text(handle: str, old: str, new: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = memories(work) / f"{handle}.md"
        path.write_text(
            path.read_text(encoding="utf-8").replace(old, new, 1), encoding="utf-8", newline="\n"
        )

    return setup


def bad_state(work: Path) -> None:
    (memories(work) / STATE).write_bytes(b"{not json")


def no_state(work: Path) -> None:
    (memories(work) / STATE).unlink()


SECRET_REASONS = {
    "supersede-secret-reason": (
        verdicts([row("judged-n", "new-n", "supersede", "key AKIAIOSFODNN7EXAMPLE")]),
        "row 1",
    ),
    "distinct-secret-reason": (
        verdicts([
            MERGE_M,
            row("same-a", "same-b", "distinct", "key AKIAIOSFODNN7EXAMPLE"),
        ]),
        "row 2",
    ),
    "secret-reason": (
        verdicts([row("judged-m", "new-m", "merge", "key AKIAIOSFODNN7EXAMPLE")]),
        "row 1",
    ),
}


@pytest.mark.parametrize("name", list(SECRET_REASONS))
def test_a_secret_reason_is_refused_on_its_row_as_python_refuses_it(name, lone, machine, tmp_path):
    setup, where = SECRET_REASONS[name]
    (code, out, err), _ = run_one(lone, machine, tmp_path, setup)
    line = f"refused\t{where}\tthe reason was refused (secret or forbidden term)"
    assert code == 0 and line in out.splitlines()
    assert err


def with_terms(text: str) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        path = work / "home" / "config" / "agent-memory" / "forbidden-terms"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    return setup


@pytest.mark.parametrize("text", ["zebra\n", "soft: zebra\n"], ids=["hard", "soft-unapproved"])
def test_a_reason_with_a_forbidden_term_is_refused_on_its_row_as_python_refuses_it(
    text, lone, machine, tmp_path
):
    setup = together(
        with_terms(text), verdicts([row("judged-m", "new-m", "merge", "the zebra pair")])
    )
    (code, out, err), _ = run_one(lone, machine, tmp_path, setup)
    line = "refused\trow 1\tthe reason was refused (secret or forbidden term)"
    assert code == 0 and line in out.splitlines()
    assert err


def state_is(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (memories(work) / STATE).write_bytes(data)

    return setup


def state_is_a_folder(work: Path) -> None:
    (memories(work) / STATE).unlink()
    (memories(work) / STATE).mkdir()


def git_store(work: Path) -> None:
    (work / "home" / "store" / ".git").mkdir()


def lock_is_a_folder(work: Path) -> None:
    (memories(work) / LOCK).unlink(missing_ok=True)
    (memories(work) / LOCK).mkdir()


def log_is(data: bytes) -> Callable[[Path], None]:
    def setup(work: Path) -> None:
        (memories(work) / LOG).write_bytes(data)

    return setup


def lock_is_a_link(work: Path) -> None:
    (memories(work) / LOCK).unlink(missing_ok=True)
    (memories(work) / LOCK).symlink_to("elsewhere")


WITH_A_DATETIME = {
    "supersede-old": (
        "judged-n",
        together(
            with_text("judged-n", "observed: 2\n", "observed: 2\nseen: 2026-11-01 10:00:00\n"),
            verdicts([MERGE_M, row("judged-n", "new-n", "supersede")]),
        ),
    ),
    "distinct": (
        "new-f",
        together(
            with_text("new-f", "observed: 2\n", "observed: 2\nseen: 2026-11-01 10:00:00\n"),
            verdicts([MERGE_M, row("judged-f", "new-f", "distinct")]),
        ),
    ),
}


@pytest.mark.parametrize("name", list(WITH_A_DATETIME))
def test_a_record_holding_a_datetime_is_written_back_as_python_writes_it(
    name, lone, machine, tmp_path
):
    """`run_one` proves every file equal to Python's; the datetime is pinned so a dropped value fails."""
    handle, setup = WITH_A_DATETIME[name]
    (code, out, _), files = run_one(lone, machine, tmp_path, setup)
    assert code == 0 and "applied" in out, out
    assert "'datetime', '2026-11-01T10:00:00.000000'" in str(files[FOLDER + f"{handle}.md"])


# Python writes the state on first use and words a state or a lock it cannot read: the whole machine must equal it.
ANSWERED = {
    "no-state": together(no_state, verdicts([MERGE_M])),
    "no-state-no-rows": together(no_state, verdicts([])),
    "no-state-not-a-list": together(no_state, verdicts("{}")),
    "no-state-in-a-repository": together(no_state, git_store, verdicts([MERGE_M])),
    "state-empty": together(state_is(b""), verdicts([MERGE_M])),
    "state-blank": together(state_is(b" \n"), verdicts([MERGE_M])),
    "state-bom": together(state_is(b"\xef\xbb\xbf{}"), verdicts([MERGE_M])),
    "state-not-a-state": together(state_is(b"[]"), verdicts([MERGE_M])),
    "state-no-judged": together(state_is(b'{"acked": 1}'), verdicts([MERGE_M])),
    "state-not-utf8": together(state_is(b"\xff{}"), verdicts([MERGE_M])),
    "state-is-a-folder": together(state_is_a_folder, verdicts([MERGE_M])),
    # Python refuses for the missing listing before it reads the log (`run_rows` reads it): the log never matters.
    "no-listing-with-a-log-that-is-not-utf8": together(
        edit_state(offered_pairs=None), log_is(b"\xff\n"), verdicts([MERGE_M])
    ),
    "no-listing-with-a-log-of-garbage": together(
        edit_state(offered_pairs=None), log_is(b"{\n"), verdicts([MERGE_M])
    ),
    "lock-is-a-folder": together(lock_is_a_folder, verdicts([MERGE_M])),
    "lock-is-a-link": together(lock_is_a_link, verdicts([MERGE_M])),
}


@pytest.mark.parametrize("name", list(ANSWERED))
def test_a_first_use_or_a_state_or_lock_python_words_is_answered_natively(
    name, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, ANSWERED[name])


REFUSED = {
    "invalid-json": verdicts("[{"),
    "empty-file": verdicts(""),
    "only-space": verdicts(" \r\n "),
    "bom": raw_bytes(b"\xef\xbb\xbf[]"),
    "not-utf8": raw_bytes(b"[\xff]"),
    "truncated-utf8": raw_bytes(b'["\xe2\x82'),
    "bad-state": together(bad_state, verdicts([MERGE_M])),
    "a-directory": lambda work: verdicts_path(work).mkdir(),
    "missing-comma": verdicts('[{"a": "x" "b": "y"}]'),
    "missing-colon": verdicts('[{"a" "x"}]'),
    "missing-value": verdicts('[{"a": }]'),
    "key-not-text": verdicts("[{1: 2}]"),
    "unterminated-string": verdicts('[{"a": "x'),
    "control-character": raw_bytes(b'["a\x01b"]'),
    "bad-escape": verdicts('["\\x"]'),
    "bad-unit-escape": verdicts('["\\u12g4", 1]'),
    "bad-second-unit-escape": verdicts('["\\ud800\\u12zz", 1]'),
    "extra-data": verdicts("[] []"),
    "number-then-garbage": verdicts("[01]"),
    "single-quotes": verdicts("['a']"),
    "on-a-later-line": raw_bytes(b'[\r\n  {"a": 1},\r\n  oops\r\n]'),
    "non-ascii-before-the-error": verdicts('["\u00e9\u20ac", \u00e9]'),
}


@pytest.mark.parametrize("name", list(REFUSED))
def test_a_verdicts_file_python_cannot_read_is_refused_in_its_words(name, lone, machine, tmp_path):
    (code, out, err), _ = run_one(lone, machine, tmp_path, REFUSED[name])
    assert (code, out) == (2, "")
    assert err.startswith("mem: cannot read the verdicts: ") or "settle-state" in err, err


# The path as the owner types it, run from the home folder where `verdicts.json` lies: Python opens `Path(arg)`.
PATH_FORMS = {
    "trailing-slash-on-a-file": ("[", "verdicts.json/", 2),
    "trailing-slash-and-dot": ("[", "verdicts.json/.", 2),
    "dot-is-a-directory": ("[", ".", 2),
    "empty-is-a-directory": ("[", "", 2),
    "dot-slash-missing": ("[", "./missing.json", 2),
    "dot-inside-missing": ("[", "x/./y", 2),
    "double-slash-missing": ("[", "x//y/", 2),
    "dot-slash-valid": (json.dumps([MERGE_M]), "./verdicts.json", 0),
    "trailing-slash-valid": (json.dumps([MERGE_M]), "verdicts.json/", 0),
    "dot-inside-valid": (json.dumps([MERGE_M]), "./././verdicts.json", 0),
}


@pytest.mark.parametrize("name", list(PATH_FORMS))
def test_a_verdicts_path_is_read_and_worded_in_the_form_python_opens(name, lone, machine, tmp_path):
    text, form, code = PATH_FORMS[name]
    args = ["settle", "apply", "--verdicts", form]
    (got, _, err), _ = run_one(lone, machine, tmp_path, verdicts(text), args, where=".")
    assert got == code, err
    if code:
        assert err.startswith("mem: cannot read the verdicts: "), err


UNREAD = {
    "lone-surrogate": verdicts('["\\ud800"]'),
    "integer-past-128-bits": verdicts("[" + "9" * 40 + "]"),
    "trailing-comma": verdicts('[{"a": 1,}]'),
    "unit-escape-at-the-end": verdicts('["\\u1234'),
}


@pytest.mark.skipif(
    sys.platform == "win32",
    reason="a read-only mode bit does not stop Windows from making a file in a folder",
)
def test_a_first_use_where_no_file_can_be_made_is_an_error(rig):
    """The `.gitignore` of the repository is written first, as Python writes it; no state is made."""
    lone, machine, tmp_path = rig
    work = reset(machine, tmp_path / "lone")
    together(no_state, git_store, verdicts([MERGE_M]))(work)
    (memories(work) / LOCK).touch()
    memories(work).chmod(0o500)
    try:
        [(code, _, err)] = execute(lone, machine, work, [Call(apply_args(work))])
    finally:
        memories(work).chmod(0o700)
    assert code != 0 and err.startswith("mem: ") and "mem-py" not in err, (code, err)
    assert not (memories(work) / ".settle-state.json").exists()


PYTHON_VALUES = {
    "nan": verdicts('[{"a": NaN}]'),
    "infinity": verdicts("[Infinity]"),
    "huge-float": verdicts("[1e999]"),
    "boolean": verdicts("[true]"),
    "boolean-top-level": verdicts("false"),
    "integer-128-bits": verdicts("[" + str(2**127 - 1) + ", " + str(-(2**127)) + "]"),
    "duplicate-keys": verdicts(
        '[{"a": "x", "a": "y", "b": "n", "decision": "nothing", "reason": ""}]'
    ),
    "duplicate-keys-last-wins": verdicts(
        '[{"a": 1, "a": "judged-n", "b": "new-n", "decision": "nothing", "reason": "x"}]'
    ),
    "values-of-every-type-beside-the-texts": verdicts(
        '[{"a": "judged-n", "b": "new-n", "decision": "nothing", "reason": "x", '
        '"n": NaN, "t": true, "f": [1e16, -Infinity, null], "i": -0}]'
    ),
}


@pytest.mark.parametrize("name", list(PYTHON_VALUES))
def test_a_value_only_pythons_reader_holds_is_read_as_python_reads_it(
    name, lone, machine, tmp_path
):
    run_one(lone, machine, tmp_path, PYTHON_VALUES[name])


@pytest.mark.parametrize("name", list(UNREAD))
def test_a_verdicts_file_the_binary_cannot_read_is_refused(name, rig):
    lone, machine, tmp_path = rig
    work = reset(machine, tmp_path / "lone")
    UNREAD[name](work)
    before = snapshot(work)
    [(code, out, err)] = execute(lone, machine, work, [Call(apply_args(work))])
    assert snapshot(work) == before, "the binary wrote before it refused"
    assert (code, out) == (2, "") and err.startswith("mem: ") and "mem-py" not in err, err
